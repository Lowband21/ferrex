package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.api.ServerConfig
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.time.Instant
import java.time.DateTimeException
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext
import kotlinx.serialization.SerializationException
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.Authenticator
import okhttp3.CookieJar
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody

/** Captured actual credential publication. Foundation changes isCurrent on refresh/logout/server replacement. */
class CompanionHttpBinding(
    val authority: CompanionAuthority,
    baseUrl: String,
    private val bearer: String,
    private val isCurrent: () -> Boolean,
) {
    internal val base: HttpUrl = baseUrl.toHttpUrl()
    init {
        require(base.username.isEmpty() && base.password.isEmpty() && base.query == null && base.fragment == null &&
            base.toString().trimEnd('/') == ServerConfig.transportUrl(authority.serverOrigin).trimEnd('/') && bearer.isNotBlank()) { "Invalid companion binding" }
    }
    internal fun current() = runCatching(isCurrent).getOrDefault(false)
    internal fun request(path: String) = Request.Builder().url(base.toString().trimEnd('/') + path)
        .header("Authorization", "Bearer $bearer").header("Accept", "application/json")
    override fun toString() = "CompanionHttpBinding(redacted)"
    companion object {
        /** Existing refresh can change credentialRevision without sessionEpoch; capture both. */
        fun capture(auth: AuthInterceptor, baseUrl: String, accountId: String, loginGeneration: String,
                    serverAuthSessionId: String? = null, controllerDeviceSessionId: String? = null,
                    controllerClientDeviceId: String? = null, serverSessionCurrent: () -> String? = { serverAuthSessionId },
                    accountCurrent: () -> Boolean): CompanionHttpBinding? = runCatching {
            val request = auth.bindAuthRequest(baseUrl)
            val credential = auth.contentAccessCredential()
            val token = credential.bearer ?: return@runCatching null
            if (request.bearer != token || request.epoch != credential.epoch || !auth.isCurrent(request) || !accountCurrent()) return@runCatching null
            listOfNotNull(serverAuthSessionId, controllerDeviceSessionId, controllerClientDeviceId).forEach(::WireUuid)
            if (serverSessionCurrent() != serverAuthSessionId) return@runCatching null
            val origin = if (ServerConfig.isDirect(request.identity)) request.identity
                else request.baseUrl.toHttpUrl().toString().trimEnd('/')
            CompanionHttpBinding(CompanionAuthority(origin, accountId, loginGeneration,
                "${request.generation}:${credential.epoch}:${credential.revision}", serverAuthSessionId,
                controllerDeviceSessionId, controllerClientDeviceId), request.baseUrl, token) {
                val current = auth.contentAccessCredential()
                auth.isCurrent(request) && current.epoch == credential.epoch && current.revision == credential.revision &&
                    current.bearer == token && serverSessionCurrent() == serverAuthSessionId && accountCurrent()
            }
        }.getOrNull()
    }
}
enum class CompanionDelivery { NotDispatched, ReadOnly, Rejected, Uncertain }
enum class CompanionHttpFailure { BindingChanged, Unavailable, InvalidRequest, Transport, Http, RedirectRefused, InvalidResponse, ResponseTooLarge, JournalUnavailable, AlreadyConsumed, MissingIdentity }
sealed interface CompanionHttpResult<out T> {
    data class Success<T>(val value: T) : CompanionHttpResult<T>
    data class Failure(val reason: CompanionHttpFailure, val delivery: CompanionDelivery, val status: Int? = null, val code: String? = null, val blocker: PlaybackBlocker? = null) : CompanionHttpResult<Nothing>
}
/** Constructed only from a current request and an fsynced journal. No recovered POST constructor. */
class PreparedConnectedCommand private constructor(
    val authority: CompanionAuthority,
    internal val request: SubmitCommand,
    internal val body: String,
    internal val separate: SubmitSeparatePlayback? = null,
) {
    internal val consumed = AtomicBoolean(false)
    val operationId: WireUuid get() = request.operationId
    fun originalBytes(): ByteArray = body.toByteArray(Charsets.UTF_8)
    override fun toString() = "PreparedConnectedCommand(operationId=${operationId.value})"
    companion object {
        internal fun create(authority: CompanionAuthority, request: SubmitCommand, body: String, separate: SubmitSeparatePlayback? = null) = PreparedConnectedCommand(authority, request, body, separate)
    }
}

/** Exact C1 + connected routes. No redirect, auth refresh, transparent retry or automatic selection/replay. */
class ConnectedCompanionClient(
    private val binding: CompanionHttpBinding,
    http: OkHttpClient,
    private val journal: CompanionCommandJournal,
    private val io: CoroutineDispatcher = Dispatchers.IO,
    val reliablePlaybackRequested: Boolean = false,
    val playbackSessionRequested: Boolean = false,
    val nativeObservationRequested: Boolean = false,
    val passiveQuiescenceRequested: Boolean = false,
    private val monotonicMicros: () -> Long = { android.os.SystemClock.elapsedRealtimeNanos() / 1_000 },
) {
    val authority: CompanionAuthority get() = binding.authority
    fun isCurrent(): Boolean = binding.current()
    private val client = http.newBuilder().apply {
        interceptors().clear(); networkInterceptors().clear()
        authenticator(Authenticator.NONE); proxyAuthenticator(Authenticator.NONE); cookieJar(CookieJar.NO_COOKIES)
        followRedirects(false); followSslRedirects(false); retryOnConnectionFailure(false)
        callTimeout(5, java.util.concurrent.TimeUnit.SECONDS)
        connectTimeout(3, java.util.concurrent.TimeUnit.SECONDS)
        readTimeout(5, java.util.concurrent.TimeUnit.SECONDS)
    }.build()
    @Volatile private var capabilities: ConnectedServiceCapabilities? = null
    @Volatile private var liveVersion = 0
    @Volatile private var httpDowngraded = false
    @Volatile private var sessionDowngraded = false
    @Volatile private var nativeObservationDowngraded = false
    @Volatile private var nativeObservationSupported = false
    @Volatile private var passiveQuiescenceDowngraded = false
    fun liveProtocol(version: Int) { liveVersion = version }
    /** Controller HTTP negotiation is independent of this phone's native executor and live connection. */
    fun reliableControllerAvailable() = reliablePlaybackRequested && !httpDowngraded && capabilities?.reliableTransferVersion == 2
    /** Native/live receiver paths retain their additional socket protocol gate. */
    fun reliableAvailable() = reliableControllerAvailable() && liveVersion in 2..3
    fun sessionProjectionAvailable() = playbackSessionRequested && !sessionDowngraded && capabilities?.playbackSessionVersion == 1

    fun nativeObservationAvailable() = nativeObservationRequested && nativeObservationSupported
    fun passiveQuiescenceAvailable() = passiveQuiescenceRequested && !passiveQuiescenceDowngraded &&
        nativeObservationAvailable() && capabilities?.passiveQuiescenceVersion == 1

    /** HTTP support belongs to this authenticated binding, not to one socket connection. */
    suspend fun receiverSocketProtocol(): Int? {
        if (nativeObservationAvailable()) return 3
        val advertised = (capabilities() as? CompanionHttpResult.Success)?.value ?: return null
        return when {
            nativeObservationAvailable() -> 3
            reliablePlaybackRequested && advertised.reliableTransferVersion == 2 -> 2
            else -> 1
        }
    }

    suspend fun capabilities(): CompanionHttpResult<ConnectedServiceCapabilities> {
        fun path(session: Boolean, native: Boolean): String {
            val query = buildList {
                if (reliablePlaybackRequested && !httpDowngraded) add("reliable_transfer_version=2")
                if (session) add("playback_session_version=1")
                if (native) add("native_observation_version=1")
                if (native && passiveQuiescenceRequested && !passiveQuiescenceDowngraded) add("passive_quiescence_version=1")
            }
            return "$CONNECTED/capabilities" + if (query.isEmpty()) "" else query.joinToString("&", prefix = "?")
        }
        var result = get<ConnectedServiceCapabilities>(path(playbackSessionRequested && !sessionDowngraded, nativeObservationRequested && !nativeObservationDowngraded))
        if (passiveQuiescenceRequested && !passiveQuiescenceDowngraded && result is CompanionHttpResult.Failure &&
            (result.status in setOf(400, 404) || result.code == "unsupported_protocol")) {
            passiveQuiescenceDowngraded = true
            result = get<ConnectedServiceCapabilities>(path(playbackSessionRequested && !sessionDowngraded, nativeObservationRequested && !nativeObservationDowngraded))
        }
        if (nativeObservationRequested && !nativeObservationSupported && !nativeObservationDowngraded && result is CompanionHttpResult.Failure && (result.status in setOf(400, 404) || result.code == "unsupported_protocol")) {
            nativeObservationDowngraded = true
            result = get<ConnectedServiceCapabilities>(path(playbackSessionRequested && !sessionDowngraded, false))
        }
        if (playbackSessionRequested && !sessionDowngraded && result is CompanionHttpResult.Failure && result.status in setOf(400, 404)) {
            sessionDowngraded = true
            result = get<ConnectedServiceCapabilities>(path(false, false))
        }
        if (reliablePlaybackRequested && result is CompanionHttpResult.Failure && result.status in setOf(400, 404)) {
            httpDowngraded = true
            result = get<ConnectedServiceCapabilities>("$CONNECTED/capabilities")
        }
        if (result is CompanionHttpResult.Success) {
            if (result.value.version != 1) return failure(CompanionHttpFailure.InvalidResponse, CompanionDelivery.ReadOnly)
            if (nativeObservationSupported && result.value.nativeObservationVersion != 1)
                return failure(CompanionHttpFailure.InvalidResponse, CompanionDelivery.ReadOnly)
            if (nativeObservationRequested && !nativeObservationDowngraded && result.value.nativeObservationVersion == 1)
                nativeObservationSupported = true
            capabilities = result.value
        }
        return result
    }
    suspend fun targets(): CompanionHttpResult<List<ReceiverPresence>> = get("$C1/targets")
    suspend fun presenceCapabilities(): CompanionHttpResult<PresenceCapabilities> = get("$C1/capabilities") {
        it.version == 1 && it.targetPresence && it.presenceSeconds in 1..3600 && it.heartbeatSeconds in 1..3600 && it.grantSeconds in 1..3600
    }
    /** Device-scoped CAS input may describe an old revoked incarnation, not executable authority. */
    suspend fun currentReceiver(): CompanionHttpResult<ReceiverPresence?> = get("$C1/receivers/current") { it == null || ownReceiver(it) }
    suspend fun registration(requestId: WireUuid): CompanionHttpResult<ReceiverPresence> = get("$C1/registrations/${requestId.value}") { ownReceiver(it) }
    suspend fun register(request: RegisterReceiver): CompanionHttpResult<ReceiverPresence> {
        if (request.protocolVersion != 1 || request.supportedActions.isNotEmpty() || authority.controllerDeviceSessionId == null || authority.controllerClientDeviceId == null)
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return post("$C1/receivers", connectedJson.encodeToString(request)) { ownReceiver(it) && it.platform == request.platform }
    }
    suspend fun heartbeat(incarnation: WireUuid, request: ReceiverHeartbeat): CompanionHttpResult<ReceiverPresence> =
        post("$C1/receivers/${incarnation.value}/heartbeat", connectedJson.encodeToString(request)) { ownReceiver(it) && it.incarnation == incarnation }
    suspend fun renew(grantId: WireUuid, request: RenewSelection): CompanionHttpResult<SelectionGrant> =
        execute("$C1/grants/${grantId.value}", connectedJson.encodeToString(request), { it.grantId == grantId }, method = "PUT")
    private fun ownReceiver(presence: ReceiverPresence): Boolean =
        presence.deviceSessionId.value == authority.controllerDeviceSessionId && presence.clientDeviceId.value == authority.controllerClientDeviceId

    /** Caller invokes only for an explicit target/pair choice. An uncertain result is never retried here. */
    suspend fun select(request: SelectTarget): CompanionHttpResult<SelectionGrant> = post<SelectionGrant>("$C1/grants", connectedJson.encodeToString(request)) { grant ->
        grant.target.deviceSessionId == request.targetDeviceSessionId && grant.target.incarnation == request.expectedIncarnation
    }
    suspend fun readSelection(id: WireUuid): CompanionHttpResult<SelectionGrant> = get("$C1/grants/${id.value}") { it.grantId == id }
    suspend fun connect(request: ConnectSelection): CompanionHttpResult<ConnectedGrant> = post("$CONNECTED/grants", connectedJson.encodeToString(request)) {
        it.selectionGrantId == request.selectionGrantId
    }
    suspend fun state(grant: ConnectedGrant, timeoutMillis: Long = 5_000): CompanionHttpResult<ReceiverSnapshot?> {
        if (sessionProjectionAvailable()) return when (val read = selectedPlayback(grant, timeoutMillis)) {
            is CompanionHttpResult.Success -> CompanionHttpResult.Success(read.value.projection.observation)
            is CompanionHttpResult.Failure -> read
        }
        return getBounded("$CONNECTED/grants/${grant.grantId.value}/state", timeoutMillis) {
            it == null || runCatching { it.validate(); it.fence.incarnation == grant.targetIncarnation }.getOrDefault(false)
        }
    }

    /** The new-client read supplies state, ownership, active authority and timeline in one transaction. */
    suspend fun playback(grant: ConnectedGrant, timeoutMillis: Long = 5_000): CompanionHttpResult<CompanionPlaybackRead> {
        if (sessionProjectionAvailable()) return when (val read = selectedPlayback(grant, timeoutMillis)) {
            is CompanionHttpResult.Success -> CompanionHttpResult.Success(CompanionPlaybackRead(
                read.value.projection.observation, read.value.projection.session, read.value))
            is CompanionHttpResult.Failure -> read
        }
        val observed = state(grant, timeoutMillis)
        if (observed is CompanionHttpResult.Failure) return observed
        val session = if (capabilities?.reliableTransferVersion == 2) {
            when (val read = playbackSession(grant, timeoutMillis)) {
                is CompanionHttpResult.Success -> read.value
                is CompanionHttpResult.Failure -> return read
            }
        } else null
        return CompanionHttpResult.Success(CompanionPlaybackRead((observed as CompanionHttpResult.Success).value, session))
    }

    suspend fun selectedPlayback(grant: ConnectedGrant, timeoutMillis: Long = 5_000): CompanionHttpResult<ReceivedSessionPlayback> {
        if (!sessionProjectionAvailable()) return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.ReadOnly)
        return readPlaybackProjection("$CONNECTED/grants/${grant.grantId.value}/playback?playback_session_version=1", timeoutMillis) {
            it.output.incarnation == grant.targetIncarnation
        }
    }

    suspend fun receiverPlayback(receiver: ReceiverKey, timeoutMillis: Long = 5_000): CompanionHttpResult<ReceivedSessionPlayback> {
        if (!sessionProjectionAvailable() || !ownBoundary(receiver)) return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.ReadOnly)
        return readPlaybackProjection("$CONNECTED/receivers/${receiver.incarnation}/playback?playback_session_version=1", timeoutMillis) {
            it.output.incarnation.value == receiver.incarnation && it.output.clientDeviceId.value == authority.controllerClientDeviceId
        }
    }

    private suspend fun readPlaybackProjection(path: String, timeoutMillis: Long,
        matches: (SessionPlaybackProjection) -> Boolean): CompanionHttpResult<ReceivedSessionPlayback> {
        val sent = monotonicMicros()
        val result = getBounded<SessionPlaybackProjection>(path, timeoutMillis) {
            runCatching { it.validate(); require(matches(it)) }.isSuccess
        }
        val arrived = monotonicMicros()
        return when (result) {
            is CompanionHttpResult.Success -> if (sent >= 0 && arrived >= sent)
                CompanionHttpResult.Success(ReceivedSessionPlayback(result.value, sent, arrived))
                else failure(CompanionHttpFailure.InvalidResponse, CompanionDelivery.ReadOnly)
            is CompanionHttpResult.Failure -> result
        }
    }

    suspend fun queue(grant: ConnectedGrant): CompanionHttpResult<QueueSnapshot> = get("$CONNECTED/grants/${grant.grantId.value}/queue") {
        runCatching { it.validate(capabilities?.maxQueueEntries ?: 64) }.isSuccess
    }

    suspend fun publish(incarnation: WireUuid, snapshot: ReceiverSnapshot): CompanionHttpResult<ReceiverSnapshot> {
        if (snapshot.fence.incarnation != incarnation || runCatching { snapshot.validate() }.isFailure)
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return execute("$CONNECTED/receivers/${incarnation.value}/state", connectedJson.encodeToString(snapshot),
            { it == snapshot }, method = "PUT")
    }
    suspend fun localEvent(incarnation: WireUuid, request: LocalSupersession): CompanionHttpResult<Long> =
        post("$CONNECTED/receivers/${incarnation.value}/local-events", connectedJson.encodeToString(request)) { it >= 0 }

    /** Receiver HTTP transport only. Runtime remains the sole execution/journal/drain owner. */
    suspend fun receiverEvents(incarnation: WireUuid, after: Long): CompanionHttpResult<CommandEventPage> {
        if (after < 0) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return get("$CONNECTED/receivers/${incarnation.value}/commands?after=$after") { page ->
            page.nextSequence >= after && page.events.size <= (capabilities?.maxEventPage ?: 64) &&
                page.events.map { it.eventSequence }.distinct().size == page.events.size &&
                page.events.zipWithNext().all { (a, b) -> a.eventSequence < b.eventSequence } &&
                page.events.all { it.eventSequence > after && it.eventSequence <= page.nextSequence && validDelivery(it) &&
                    it.receipt.expected.fence.incarnation == incarnation }
        }
    }
    suspend fun acknowledgeReceiverDelivery(delivery: CommandDelivery): CompanionHttpResult<CommandReceipt> {
        if (!validDelivery(delivery)) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return post("$CONNECTED/commands/${delivery.receipt.operationId.value}/delivered",
            connectedJson.encodeToString(AcknowledgeDelivery(delivery.payloadDigest))) { matchesDelivery(delivery, it) }
    }
    /** No retry on lost response. A GET/retired historical receipt can never return this fresh wrapper. */
    suspend fun authorizeReceiver(delivery: CommandDelivery, snapshot: ReceiverSnapshot): CompanionHttpResult<FreshReceiverAuthorization> {
        val cap = capabilities
        if (cap?.commandLifecycle != true || delivery.receipt.expected.context?.contextKind()?.let { it !in cap.contexts } == true ||
            delivery.receipt.action.actionKind() !in cap.actions ||
            delivery.receipt.action.actionKind() !in setOf(ActionKind.Play, ActionKind.Pause, ActionKind.Seek, ActionKind.SetVolume,
                ActionKind.SetMuted, ActionKind.SelectAudio, ActionKind.SelectSubtitle))
            return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        val expected = delivery.receipt.expected
        if (!validDelivery(delivery) || delivery.receipt.execution != Execution.Pending || runCatching { snapshot.validate() }.isFailure ||
            expected.context == null && delivery.receipt.action.actionKind() !in setOf(ActionKind.SetVolume, ActionKind.SetMuted) ||
            snapshot.fence != expected.fence || snapshot.context != expected.context || !snapshot.reachesExpectedCursor(expected.snapshotSequence) ||
            delivery.receipt.action.actionKind() !in snapshot.capabilities.actions)
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        val body = connectedJson.encodeToString(AuthorizeCommand(delivery.payloadDigest, snapshot))
        val result = post<ExecutionPermit>("$CONNECTED/commands/${delivery.receipt.operationId.value}/authorize", body) {
            it.operationId == delivery.receipt.operationId && it.action == delivery.receipt.action &&
                it.expected == snapshot.expected() && it.prepared == null && runCatching { Instant.parse(it.expiresAt) }.isSuccess
        }
        return when (result) {
            is CompanionHttpResult.Success -> CompanionHttpResult.Success(FreshReceiverAuthorization.captured(authority, result.value,
                delivery.payloadDigest, body, connectedJson.encodeToString(result.value), delivery.receipt.expected, binding::current))
            is CompanionHttpResult.Failure -> result
        }
    }
    /** Real empty allocation or actual busy source comes from Runtime, never guessed by this transport. */
    suspend fun authorizeOrdinaryPlayNow(delivery: CommandDelivery, actual: ReceiverSnapshot): CompanionHttpResult<FreshReceiverAuthorization> {
        if (!ordinaryStartAllowed()) return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        val action = delivery.receipt.action as? Action.PlaySelected
        val selected = action?.target
        val target = selected as? StartTarget.OrdinaryMedia
        if (!validDelivery(delivery) || delivery.receipt.execution != Execution.Pending || action?.placement != com.ferrex.android.core.companion.wire.Placement.Now ||
            selected == null || target?.mediaId?.playable == false)
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        val old = delivery.receipt.expected
        val idle = old.context == null
        if (idle && target == null) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        if (selected.contextKind() !in (capabilities?.contexts ?: emptyList())) return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        val valid = runCatching {
            actual.validate()
            require(ContextKind.Ordinary in actual.capabilities.contexts && selected.contextKind() in actual.capabilities.contexts && ActionKind.PlaySelected in actual.capabilities.actions)
            require(actual.fence.incarnation == old.fence.incarnation && actual.fence.controlEpoch == old.fence.controlEpoch)
            if (idle) require(actual.context == null && actual.state == RuntimeState.Idle && actual.position == null &&
                actual.fence.localGeneration > old.fence.localGeneration && actual.advancesExpectedCursor(old.snapshotSequence))
            else require(old.context is PlaybackContext.Ordinary && actual.context == old.context && actual.fence == old.fence &&
                actual.reachesExpectedCursor(old.snapshotSequence) && actual.state in setOf(RuntimeState.Playing, RuntimeState.Paused))
        }.isSuccess
        if (!valid) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        val body = connectedJson.encodeToString(AuthorizeCommand(delivery.payloadDigest, actual))
        val result = post<ExecutionPermit>("$CONNECTED/commands/${delivery.receipt.operationId.value}/authorize", body) {
            it.operationId == delivery.receipt.operationId && it.action == action && it.expected == actual.expected() &&
                runCatching { Instant.parse(it.expiresAt) }.isSuccess &&
                if (idle) (it.prepared as? PreparedPlayback.Ordinary)?.validFor(requireNotNull(target), authority.controllerClientDeviceId) == true else it.prepared == null
        }
        return when (result) {
            is CompanionHttpResult.Success -> CompanionHttpResult.Success(FreshReceiverAuthorization.captured(authority, result.value,
                delivery.payloadDigest, body, connectedJson.encodeToString(result.value), delivery.receipt.expected, binding::current,
                if (idle) ReceiverAuthorizationPurpose.IdleOrdinaryLoad else ReceiverAuthorizationPurpose.OrdinarySourceQuiesce))
            is CompanionHttpResult.Failure -> result
        }
    }
    /** Released ordinary Stop -> canonical channel target, through the same original closure/allocation packet. */
    suspend fun authorizeOrdinaryChannelReplacement(delivery: CommandDelivery, sourcePermit: ExecutionPermit,
        capturedBody: String): CompanionHttpResult<ChannelStartResult> {
        val action = delivery.receipt.action as? Action.PlaySelected
        val targetKind = action?.channelStartContext()
        if (!ordinaryStartAllowed() || targetKind == null || targetKind !in (capabilities?.contexts ?: emptyList()))
            return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        val packet = runCatching { connectedJson.decodeFromString<AuthorizeOrdinaryReplacement>(capturedBody) }.getOrNull()
        if (!validDelivery(delivery) || packet == null || capturedBody.toByteArray(Charsets.UTF_8).size > 65_536 ||
            delivery.receipt.expected.context !is PlaybackContext.Ordinary || sourcePermit.operationId != delivery.receipt.operationId ||
            sourcePermit.action != action || sourcePermit.expected.fence != delivery.receipt.expected.fence ||
            sourcePermit.expected.context != delivery.receipt.expected.context || !packet.sourceSnapshot.reachesExpectedCursor(delivery.receipt.expected.snapshotSequence, sourcePermit.expected.snapshotSequence) ||
            !packet.validFor(sourcePermit)) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return when (val result = post<ChannelStartReply>("$CONNECTED/commands/${delivery.receipt.operationId.value}/authorize-channel-replacement", capturedBody) { reply ->
            when (reply) {
                is ChannelStartReply.Facts -> reply.validFor(delivery.receipt.operationId, delivery.receipt.expected, action) &&
                    if (reply.outcome in setOf(ChannelStartOutcome.Waiting, ChannelStartOutcome.Exhausted, ChannelStartOutcome.NeedsAttention))
                        reply.receipt.executionId in setOf(null, sourcePermit.executionId) && reply.receipt.reason == reply.outcome.ordinaryReplacementNoLoadReason()
                    else reply.receipt.executionId != null && reply.receipt.executionId != sourcePermit.executionId &&
                        reply.receipt.reason in ordinaryReplacementReasons &&
                        (reply.targetFailedBeforeEffect == null || reply.targetFailedBeforeEffect.expected == packet.runtime.fence)
                is ChannelStartReply.Prepare -> matchesDelivery(delivery, reply.receipt) && reply.receipt.execution == Execution.Authorized &&
                    reply.receipt.executionId == reply.permit.executionId && reply.permit.executionId != sourcePermit.executionId &&
                    reply.receipt.reason == "replacement_source_closed_before_load" && reply.permit.operationId == delivery.receipt.operationId &&
                    reply.permit.action == action && reply.permit.expected == packet.runtime.expected() &&
                    reply.permit.prepared?.validForChannel(action.target) == true && runCatching { Instant.parse(reply.permit.expiresAt) }.isSuccess
            }
        }) {
            is CompanionHttpResult.Failure -> result
            is CompanionHttpResult.Success -> CompanionHttpResult.Success(when (val reply = result.value) {
                is ChannelStartReply.Facts -> ChannelStartResult.Facts(reply)
                is ChannelStartReply.Prepare -> ChannelStartResult.Prepared(reply.receipt, FreshReceiverAuthorization.captured(authority, reply.permit,
                    delivery.payloadDigest, capturedBody, connectedJson.encodeToString(reply.permit), delivery.receipt.expected,
                    binding::current, ReceiverAuthorizationPurpose.OrdinaryReplacementLoad))
            })
        }
    }
    /** Runtime supplies its once-captured/persisted closure + original Stop + actual allocation bytes. */
    suspend fun authorizeOrdinaryNextEpisode(delivery: CommandDelivery, actual: ReceiverSnapshot): CompanionHttpResult<FreshReceiverAuthorization> {
        if (!ordinaryNextAllowed()) return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        val source = delivery.receipt.expected
        val valid = runCatching {
            require(validDelivery(delivery) && delivery.receipt.action == Action.NextEpisode && source.context is PlaybackContext.Ordinary &&
                source.context.binding.mediaId.kind == MediaId.Kind.Episode)
            actual.validate()
            require(actual.fence == source.fence && actual.context == source.context && actual.reachesExpectedCursor(source.snapshotSequence) &&
                actual.state in setOf(RuntimeState.Playing, RuntimeState.Paused) && ContextKind.Ordinary in actual.capabilities.contexts &&
                setOf(ActionKind.NextEpisode, ActionKind.PlaySelected).all { it in actual.capabilities.actions })
        }.isSuccess
        if (!valid) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        val body = connectedJson.encodeToString(AuthorizeCommand(delivery.payloadDigest, actual))
        val result = post<ExecutionPermit>("$CONNECTED/commands/${delivery.receipt.operationId.value}/authorize", body) {
            it.operationId == delivery.receipt.operationId && it.action == Action.NextEpisode && it.expected == actual.expected() && it.prepared == null &&
                runCatching { Instant.parse(it.expiresAt) }.isSuccess
        }
        return when (result) {
            is CompanionHttpResult.Success -> CompanionHttpResult.Success(FreshReceiverAuthorization.captured(authority, result.value,
                delivery.payloadDigest, body, connectedJson.encodeToString(result.value), source, binding::current, ReceiverAuthorizationPurpose.OrdinarySourceQuiesce))
            is CompanionHttpResult.Failure -> result
        }
    }
    suspend fun authorizeOrdinaryReplacement(delivery: CommandDelivery, sourcePermit: ExecutionPermit,
                                            capturedBody: String): CompanionHttpResult<OrdinaryReplacementResult> {
        val next = delivery.receipt.action == Action.NextEpisode
        if (if (next) !ordinaryNextAllowed() else !ordinaryStartAllowed()) return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        val packet = runCatching { connectedJson.decodeFromString<AuthorizeOrdinaryReplacement>(capturedBody) }.getOrNull()
        val action = delivery.receipt.action
        val selected = action as? Action.PlaySelected
        val target = selected?.target as? StartTarget.OrdinaryMedia
        if (!validDelivery(delivery) || packet == null || capturedBody.toByteArray().size > 65_536 ||
            sourcePermit.operationId != delivery.receipt.operationId || sourcePermit.action != action ||
            (!next && (selected?.placement != com.ferrex.android.core.companion.wire.Placement.Now || target == null)) ||
            !packet.validFor(sourcePermit) || next && (delivery.receipt.expected.context as? PlaybackContext.Ordinary)?.binding?.mediaId?.kind != MediaId.Kind.Episode)
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        val result = post<OrdinaryReplacementReply>("$CONNECTED/commands/${delivery.receipt.operationId.value}/authorize-ordinary-replacement", capturedBody) { reply ->
            when (reply) {
                is OrdinaryReplacementReply.Facts -> matchesDelivery(delivery, reply.receipt) && runCatching { reply.targetFailedBeforeEffect?.validateFor(reply.receipt) }.isSuccess
                is OrdinaryReplacementReply.Prepare -> matchesDelivery(delivery, reply.receipt) &&
                    reply.receipt.execution == Execution.Authorized && reply.receipt.executionId == reply.permit.executionId &&
                    reply.receipt.reason == "replacement_source_closed_before_load" && reply.permit.executionId != sourcePermit.executionId &&
                    reply.permit.operationId == delivery.receipt.operationId && reply.permit.action == action && reply.permit.expected == packet.runtime.expected() &&
                    (reply.permit.prepared as? PreparedPlayback.Ordinary)?.let { prepared ->
                        if (next) prepared.validForNextEpisode(delivery.receipt.expected.context, authority.controllerClientDeviceId)
                        else prepared.validFor(requireNotNull(target), authority.controllerClientDeviceId)
                    } == true &&
                    runCatching { Instant.parse(reply.permit.expiresAt) }.isSuccess
            }
        }
        return when (result) {
            is CompanionHttpResult.Success -> when (val reply = result.value) {
                is OrdinaryReplacementReply.Facts -> CompanionHttpResult.Success(OrdinaryReplacementResult.Facts(reply.receipt, reply.targetFailedBeforeEffect))
                is OrdinaryReplacementReply.Prepare -> CompanionHttpResult.Success(OrdinaryReplacementResult.Prepared(reply.receipt,
                    FreshReceiverAuthorization.captured(authority, reply.permit, delivery.payloadDigest, capturedBody,
                        connectedJson.encodeToString(reply.permit), delivery.receipt.expected, binding::current, ReceiverAuthorizationPurpose.OrdinaryReplacementLoad)))
            }
            is CompanionHttpResult.Failure -> result // Admission failure is stage-specific, never whole-replacement BeforeEffect.
        }
    }
    private fun ordinaryStartAllowed(): Boolean = capabilities?.let { it.commandLifecycle && ContextKind.Ordinary in it.contexts && ActionKind.PlaySelected in it.actions } == true
    private fun ordinaryNextAllowed(): Boolean = capabilities?.let { it.commandLifecycle && ContextKind.Ordinary in it.contexts &&
        setOf(ActionKind.NextEpisode, ActionKind.PlaySelected).all { action -> action in it.actions } } == true

    /** Source-only permit: Runtime must join its sole executor and original channel Checkpoint. */
    suspend fun authorizeChannelNextSource(delivery: CommandDelivery, actual: ReceiverSnapshot): CompanionHttpResult<FreshChannelSourceAuthorization> {
        val kind = delivery.receipt.action.channelNextContext(delivery.receipt.expected.context)
        if (kind == null || capabilities?.let { it.commandLifecycle && kind in it.contexts && delivery.receipt.action.actionKind() in it.actions } != true)
            return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        if (!validDelivery(delivery) || delivery.receipt.execution != Execution.Pending || runCatching {
            actual.validate()
            require(actual.fence == delivery.receipt.expected.fence && actual.context == delivery.receipt.expected.context &&
                actual.reachesExpectedCursor(delivery.receipt.expected.snapshotSequence) && actual.state in setOf(RuntimeState.Playing, RuntimeState.Paused) &&
                delivery.receipt.action.actionKind() in actual.capabilities.actions)
        }.isFailure) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        val body = connectedJson.encodeToString(AuthorizeCommand(delivery.payloadDigest, actual))
        return when (val result = post<ExecutionPermit>("$CONNECTED/commands/${delivery.receipt.operationId.value}/authorize", body) {
            it.operationId == delivery.receipt.operationId && it.action == delivery.receipt.action && it.expected == actual.expected() && it.prepared == null &&
                runCatching { Instant.parse(it.expiresAt) }.isSuccess
        }) {
            is CompanionHttpResult.Failure -> result
            is CompanionHttpResult.Success -> CompanionHttpResult.Success(FreshChannelSourceAuthorization.captured(authority, result.value,
                delivery.payloadDigest, body, delivery.receipt.expected, ChannelSourceAuthorizationPurpose.Quiesce, binding::current))
        }
    }
    suspend fun authorizeChannelNext(delivery: CommandDelivery, sourcePermit: ExecutionPermit,
        capturedBody: String): CompanionHttpResult<ChannelSourceReplacementResult> {
        val kind = delivery.receipt.action.channelNextContext(delivery.receipt.expected.context)
        if (kind == null || capabilities?.let { it.commandLifecycle && kind in it.contexts && delivery.receipt.action.actionKind() in it.actions } != true)
            return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        val packet = runCatching { connectedJson.decodeFromString<AuthorizeChannelNext>(capturedBody) }.getOrNull()
        if (!validDelivery(delivery) || packet == null || capturedBody.toByteArray(Charsets.UTF_8).size > 65_536 ||
            sourcePermit.operationId != delivery.receipt.operationId || sourcePermit.action != delivery.receipt.action ||
            sourcePermit.expected.fence != delivery.receipt.expected.fence || sourcePermit.expected.context != delivery.receipt.expected.context || !packet.validFor(sourcePermit))
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return when (val result = post<ChannelStartReply>("$CONNECTED/commands/${delivery.receipt.operationId.value}/authorize-channel-next", capturedBody) { reply -> when (reply) {
            is ChannelStartReply.Facts -> reply.validFor(delivery.receipt.operationId, delivery.receipt.expected, delivery.receipt.action)
            is ChannelStartReply.Prepare -> matchesDelivery(delivery, reply.receipt) && reply.receipt.execution == Execution.Authorized &&
                reply.receipt.executionId == reply.permit.executionId && reply.permit.executionId != sourcePermit.executionId &&
                reply.permit.operationId == delivery.receipt.operationId && reply.permit.action == delivery.receipt.action && reply.permit.expected == packet.runtime.expected() &&
                reply.permit.prepared?.validForChannelNext(delivery.receipt.expected.context) == true && runCatching { Instant.parse(reply.permit.expiresAt) }.isSuccess
        } }) {
            is CompanionHttpResult.Failure -> result
            is CompanionHttpResult.Success -> CompanionHttpResult.Success(when (val reply = result.value) {
                is ChannelStartReply.Facts -> ChannelSourceReplacementResult.Facts(reply)
                is ChannelStartReply.Prepare -> ChannelSourceReplacementResult.Prepared(reply.receipt, FreshChannelSourceAuthorization.captured(authority,
                    reply.permit, delivery.payloadDigest, capturedBody, delivery.receipt.expected, ChannelSourceAuthorizationPurpose.Load, binding::current))
            })
        }
    }
    suspend fun authorizeChannelSourceNow(delivery: CommandDelivery, actual: ReceiverSnapshot): CompanionHttpResult<FreshChannelSourceAuthorization> {
        if (!channelSourceReplacementAllowed(delivery)) return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        val action = delivery.receipt.action as Action.PlaySelected
        val source = delivery.receipt.expected
        if (!validDelivery(delivery) || delivery.receipt.execution != Execution.Pending || runCatching {
            actual.validate()
            require(actual.context == source.context && actual.fence == source.fence && actual.reachesExpectedCursor(source.snapshotSequence) &&
                actual.state in setOf(RuntimeState.Playing, RuntimeState.Paused) &&
                action.target.contextKind() in actual.capabilities.contexts && ActionKind.PlaySelected in actual.capabilities.actions)
        }.isFailure) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        val body = connectedJson.encodeToString(AuthorizeCommand(delivery.payloadDigest, actual))
        return when (val result = post<ExecutionPermit>("$CONNECTED/commands/${delivery.receipt.operationId.value}/authorize", body) {
            it.operationId == delivery.receipt.operationId && it.action == action && it.expected == actual.expected() && it.prepared == null &&
                runCatching { Instant.parse(it.expiresAt) }.isSuccess
        }) {
            is CompanionHttpResult.Failure -> result
            is CompanionHttpResult.Success -> CompanionHttpResult.Success(FreshChannelSourceAuthorization.captured(authority,
                result.value, delivery.payloadDigest, body, source, ChannelSourceAuthorizationPurpose.Quiesce, binding::current))
        }
    }
    /** Exact once-persisted packet; no automatic retry or substitution after uncertainty. */
    suspend fun authorizeChannelSourceReplacement(delivery: CommandDelivery, sourcePermit: ExecutionPermit,
        capturedBody: String): CompanionHttpResult<ChannelSourceReplacementResult> {
        if (!channelSourceReplacementAllowed(delivery)) return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        val action = delivery.receipt.action as Action.PlaySelected
        val packet = runCatching { connectedJson.decodeFromString<AuthorizeChannelSourceReplacement>(capturedBody) }.getOrNull()
        if (!validDelivery(delivery) || packet == null || capturedBody.toByteArray(Charsets.UTF_8).size > 65_536 ||
            sourcePermit.operationId != delivery.receipt.operationId || sourcePermit.action != action ||
            sourcePermit.expected.fence != delivery.receipt.expected.fence || sourcePermit.expected.context != delivery.receipt.expected.context ||
            !packet.sourceSnapshot.reachesExpectedCursor(delivery.receipt.expected.snapshotSequence, sourcePermit.expected.snapshotSequence) || !packet.validFor(sourcePermit))
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return when (val result = post<ChannelStartReply>("$CONNECTED/commands/${delivery.receipt.operationId.value}/authorize-channel-source-replacement", capturedBody,
            queueCasRejection = true) { reply ->
            when (reply) {
                is ChannelStartReply.Facts -> reply.validFor(delivery.receipt.operationId, delivery.receipt.expected, action)
                is ChannelStartReply.Prepare -> matchesDelivery(delivery, reply.receipt) && reply.receipt.execution == Execution.Authorized &&
                    reply.receipt.executionId == reply.permit.executionId && reply.permit.executionId != sourcePermit.executionId &&
                    reply.permit.operationId == delivery.receipt.operationId && reply.permit.action == action &&
                    reply.permit.expected == packet.runtime.expected() && runCatching { Instant.parse(reply.permit.expiresAt) }.isSuccess &&
                    when (val target = action.target) {
                        is StartTarget.OrdinaryMedia -> (reply.permit.prepared as? PreparedPlayback.Ordinary)?.validFor(target, authority.controllerClientDeviceId) == true
                        else -> reply.permit.prepared?.validForChannel(target) == true
                    }
            }
        }) {
            is CompanionHttpResult.Failure -> result // Definitive queue_changed is pre-effect; Runtime owns any explicit CAS refresh.
            is CompanionHttpResult.Success -> CompanionHttpResult.Success(when (val reply = result.value) {
                is ChannelStartReply.Facts -> ChannelSourceReplacementResult.Facts(reply)
                is ChannelStartReply.Prepare -> ChannelSourceReplacementResult.Prepared(reply.receipt,
                    FreshChannelSourceAuthorization.captured(authority, reply.permit, delivery.payloadDigest, capturedBody,
                        delivery.receipt.expected, ChannelSourceAuthorizationPurpose.Load, binding::current))
            })
        }
    }
    private fun channelSourceReplacementAllowed(delivery: CommandDelivery): Boolean {
        val action = delivery.receipt.action as? Action.PlaySelected ?: return false
        val source = delivery.receipt.expected.context ?: return false
        return source.isChannelSource() && action.placement == com.ferrex.android.core.companion.wire.Placement.Now &&
            (action.target !is StartTarget.OrdinaryMedia || action.target.mediaId.playable) && capabilities?.let {
                it.commandLifecycle && source.contextKind() in it.contexts && action.target.contextKind() in it.contexts && ActionKind.PlaySelected in it.actions
            } == true
    }
    /** Original exact-session selected readback is Facts for channel or ordinary targets, never an executor handoff. */
    suspend fun receiverSelectedFacts(originalOrigin: String, originalAuthSessionId: WireUuid, operationId: WireUuid,
        originalExpected: ExpectedPlayback, originalAction: Action): CompanionHttpResult<ChannelStartReply.Facts> {
        if (originalOrigin.trimEnd('/') != authority.serverOrigin.trimEnd('/') || originalAuthSessionId.value != authority.serverAuthSessionId)
            return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
        return when (val result = get<ChannelStartReply>("$CONNECTED/commands/${operationId.value}/selected") {
            it is ChannelStartReply.Facts && it.validFor(operationId, originalExpected, originalAction)
        }) {
            is CompanionHttpResult.Success -> CompanionHttpResult.Success(result.value as ChannelStartReply.Facts)
            is CompanionHttpResult.Failure -> result
        }
    }

    /** Released idle-only canonical Start. Original selection CAS/negotiation remains server-owned. */
    suspend fun authorizeChannelStart(delivery: CommandDelivery, actual: ReceiverSnapshot): CompanionHttpResult<ChannelStartResult> {
        val kind = delivery.receipt.action.channelStartContext()
        if (kind == null || capabilities?.let { it.commandLifecycle && kind in it.contexts && ActionKind.PlaySelected in it.actions } != true)
            return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        val action = delivery.receipt.action as Action.PlaySelected
        val old = delivery.receipt.expected
        if (!validDelivery(delivery) || delivery.receipt.execution != Execution.Pending || old.context != null || runCatching {
            actual.validate()
            require(actual.state == RuntimeState.Idle && actual.context == null && actual.position == null &&
                actual.fence.incarnation == old.fence.incarnation && actual.fence.controlEpoch == old.fence.controlEpoch &&
                actual.fence.localGeneration > old.fence.localGeneration && actual.advancesExpectedCursor(old.snapshotSequence) &&
                kind in actual.capabilities.contexts && ActionKind.PlaySelected in actual.capabilities.actions)
        }.isFailure) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        val body = connectedJson.encodeToString(AuthorizeCommand(delivery.payloadDigest, actual))
        val result = post<ChannelStartReply>("$CONNECTED/commands/${delivery.receipt.operationId.value}/authorize-channel-start", body) { reply -> when (reply) {
            is ChannelStartReply.Facts -> reply.validFor(delivery.receipt.operationId, old, action)
            is ChannelStartReply.Prepare -> matchesDelivery(delivery, reply.receipt) && reply.receipt.execution == Execution.Authorized &&
                reply.receipt.executionId == reply.permit.executionId && reply.permit.operationId == delivery.receipt.operationId &&
                reply.permit.action == action && reply.permit.expected == actual.expected() && reply.permit.prepared?.validForChannel(action.target) == true &&
                runCatching { Instant.parse(reply.permit.expiresAt) }.isSuccess
        } }
        return when (result) {
            is CompanionHttpResult.Failure -> result
            is CompanionHttpResult.Success -> CompanionHttpResult.Success(when (val reply = result.value) {
                is ChannelStartReply.Facts -> ChannelStartResult.Facts(reply)
                is ChannelStartReply.Prepare -> ChannelStartResult.Prepared(reply.receipt, FreshReceiverAuthorization.captured(authority,
                    reply.permit, delivery.payloadDigest, body, connectedJson.encodeToString(reply.permit), old, binding::current, ReceiverAuthorizationPurpose.IdleChannelLoad))
            })
        }
    }
    /** Explicit original receiver expectation; GET is always typed Facts and never a new permit. */
    suspend fun receiverChannelStartFacts(originalOrigin: String, originalAuthSessionId: WireUuid, operationId: WireUuid,
        originalExpected: ExpectedPlayback, originalAction: Action): CompanionHttpResult<ChannelStartReply.Facts> {
        if (originalOrigin.trimEnd('/') != authority.serverOrigin.trimEnd('/') || originalAuthSessionId.value != authority.serverAuthSessionId)
            return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
        return when (val result = get<ChannelStartReply>("$CONNECTED/commands/${operationId.value}/channel-start") {
            it is ChannelStartReply.Facts && it.validFor(operationId, originalExpected, originalAction)
        }) {
            is CompanionHttpResult.Success -> CompanionHttpResult.Success(result.value as ChannelStartReply.Facts)
            is CompanionHttpResult.Failure -> result
        }
    }

    /** Packet is supplied verbatim from Runtime's admitted factual record, never a later passive sample. */
    suspend fun observeReceiver(delivery: CommandDelivery, permit: ExecutionPermit, packet: ObservedCommand): CompanionHttpResult<CommandReceipt> {
        if (!validDelivery(delivery) || packet.executionId != permit.executionId || permit.operationId != delivery.receipt.operationId ||
            permit.action != delivery.receipt.action || runCatching { packet.snapshot.validate() }.isFailure ||
            packet.snapshot.fence != permit.expected.fence || !packet.snapshot.advancesExpectedCursor(permit.expected.snapshotSequence) ||
            !observedContextMatches(permit, packet))
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return post("$CONNECTED/commands/${permit.operationId.value}/observed", connectedJson.encodeToString(packet)) {
            matchesDelivery(delivery, it) && it.executionId == permit.executionId && it.execution == Execution.Observed && it.observed == packet.effect
        }
    }
    private fun observedContextMatches(permit: ExecutionPermit, packet: ObservedCommand): Boolean = when (val prepared = permit.prepared) {
        null -> packet.snapshot.context == permit.expected.context &&
            (permit.expected.context is PlaybackContext.Ordinary || packet.progress == null)
        is PreparedPlayback.Ordinary -> {
            val context = PlaybackContext.Ordinary(prepared.binding)
            val started = packet.effect as? ObservedEffect.Started
            packet.snapshot.context == context && started?.context == context && started.firstPosition == packet.snapshot.position &&
                packet.snapshot.state in setOf(RuntimeState.Playing, RuntimeState.Paused)
        }
        is PreparedPlayback.FiniteChannel, is PreparedPlayback.PersonalChannel -> {
            val context = prepared.boundaryContext()
            val started = packet.effect as? ObservedEffect.Started
            packet.snapshot.context == context && started?.context == context && started.firstPosition == packet.snapshot.position &&
                packet.snapshot.state in setOf(RuntimeState.Playing, RuntimeState.Paused) && packet.progress == null
        }
    }
    /** BeforeEffect must be Runtime's positive no-dispatch witness; ambiguous native work uses Unknown. */
    suspend fun reportReceiverFailure(delivery: CommandDelivery, permit: ExecutionPermit, kind: FailureKind): CompanionHttpResult<CommandReceipt> {
        if (!validDelivery(delivery) || permit.operationId != delivery.receipt.operationId || permit.action != delivery.receipt.action)
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return post("$CONNECTED/commands/${permit.operationId.value}/failure", connectedJson.encodeToString(ReportFailure(permit.executionId, kind))) {
            matchesDelivery(delivery, it) && it.executionId == permit.executionId &&
                (it.execution == (if (kind == FailureKind.BeforeEffect) Execution.FailedBeforeEffect else Execution.Unknown) ||
                    kind == FailureKind.BeforeEffect && permit.prepared != null && delivery.receipt.action.channelNextContext(delivery.receipt.expected.context) != null && it.execution == Execution.Unknown ||
                    kind == FailureKind.BeforeEffect && permit.prepared is PreparedPlayback.FiniteChannel && permit.action.channelStartContext() != null && it.execution == Execution.Unknown ||
                    kind == FailureKind.BeforeEffect && permit.prepared is PreparedPlayback.PersonalChannel && permit.action.channelStartContext() != null && it.execution == Execution.Unknown ||
                    kind == FailureKind.BeforeEffect && permit.prepared is PreparedPlayback.Ordinary &&
                    it.execution == Execution.Unknown && it.reason in setOf("replacement_source_closed_load_failed_before_effect", "channel_started_load_failed_before_effect",
                        "channel_source_suspended_target_load_failed_before_effect"))
        }
    }
    /** Exact-session receiver readback of Runtime's retained immutable permit identity; no execution handoff. */
    suspend fun receiverReceipt(originalServerOrigin: String, originalAuthSessionId: WireUuid,
                                originalExpected: ExpectedPlayback, originalPermit: ExecutionPermit): CompanionHttpResult<CommandReceipt> {
        if (originalServerOrigin.trimEnd('/') != authority.serverOrigin.trimEnd('/') || originalAuthSessionId.value != authority.serverAuthSessionId)
            return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
        return get("$CONNECTED/commands/${originalPermit.operationId.value}") { matchesOriginalReceiverPermit(originalExpected, originalPermit, it) }
    }
    /** Lost second reply: correlate the target to saved source/authorizer/allocation, returning Facts only. */
    suspend fun receiverChannelSourceTargetFacts(original: CompanionChannelSourceTargetCapture): CompanionHttpResult<ChannelStartReply.Facts> {
        if (original.originalServerOrigin.trimEnd('/') != authority.serverOrigin.trimEnd('/') ||
            original.originalAuthSessionId.value != authority.serverAuthSessionId)
            return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
        return when (val result = get<ChannelStartReply>("$CONNECTED/commands/${original.operationId.value}/selected") {
            it is ChannelStartReply.Facts && original.matches(it)
        }) {
            is CompanionHttpResult.Success -> CompanionHttpResult.Success(result.value as ChannelStartReply.Facts)
            is CompanionHttpResult.Failure -> result
        }
    }
    /** Renewed Full authority can reconcile a known allocated target without reconstructing its permit. */
    suspend fun retiredChannelSourceTargetFacts(original: CompanionChannelSourceTargetCapture,
        known: ChannelStartReply.Facts? = null): CompanionHttpResult<RetiredCommandFacts> {
        if (original.originalServerOrigin.trimEnd('/') != authority.serverOrigin.trimEnd('/') || authority.serverAuthSessionId == null ||
            original.originalAuthSessionId.value == authority.serverAuthSessionId)
            return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
        if (known != null && (!original.matches(known) || !original.matchesTarget(known.receipt, known.targetFailedBeforeEffect)))
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.ReadOnly)
        return get("$CONNECTED/commands/${original.operationId.value}/recovery?original_auth_session_id=${original.originalAuthSessionId.value}") {
            runCatching {
                it.validate()
                require(it.originalAuthSessionId == original.originalAuthSessionId && it.endpoint == RecoveredEndpoint.Receiver &&
                    (known == null || it.lastReceipt.sequence >= known.receipt.sequence && it.lastReceipt.executionId == known.receipt.executionId &&
                        it.lastReceipt.expiresAt == known.receipt.expiresAt && it.lastReceipt.acceptedAt == known.receipt.acceptedAt) &&
                    original.matchesRetiredTarget(it.lastReceipt, it.targetFailedBeforeEffect))
            }.isSuccess
        }
    }
    /** Explicit projection version one: a persisted no-load outcome, never reason inference or renewed execution. */
    suspend fun retiredChannelSourceReplacementFacts(original: CompanionChannelSourceTargetCapture,
        known: ChannelStartReply.Facts? = null): CompanionHttpResult<RetiredChannelSourceReplacementFacts> {
        if (original.originalServerOrigin.trimEnd('/') != authority.serverOrigin.trimEnd('/') || authority.serverAuthSessionId == null ||
            original.originalAuthSessionId.value == authority.serverAuthSessionId)
            return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
        if (known != null && !original.matches(known)) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.ReadOnly)
        val result = get<RetiredCommandOutcomeWire>("$CONNECTED/commands/${original.operationId.value}/recovery?original_auth_session_id=${original.originalAuthSessionId.value}&channel_start_outcome_version=1") {
            runCatching {
                val facts = it.facts()
                require(facts.version == 1 && facts.authorityRetired && facts.requiresFreshSelection && facts.endpoint == RecoveredEndpoint.Receiver &&
                    facts.originalAuthSessionId == original.originalAuthSessionId)
                if (it.channelStartOutcome != null) {
                    require(it.channelStartOutcome in setOf(ChannelStartOutcome.Waiting, ChannelStartOutcome.Exhausted, ChannelStartOutcome.NeedsAttention) &&
                        !facts.effectUnknown && facts.targetFailedBeforeEffect == null &&
                        original.matches(ChannelStartReply.Facts(facts.lastReceipt, it.channelStartOutcome)))
                } else {
                    facts.validate()
                    require(original.matchesRetiredTarget(facts.lastReceipt, facts.targetFailedBeforeEffect))
                }
                known?.let { prior -> require(facts.lastReceipt.sequence >= prior.receipt.sequence &&
                    facts.lastReceipt.executionId == prior.receipt.executionId && facts.lastReceipt.acceptedAt == prior.receipt.acceptedAt &&
                    facts.lastReceipt.expiresAt == prior.receipt.expiresAt &&
                    (prior.outcome !in setOf(ChannelStartOutcome.Waiting, ChannelStartOutcome.Exhausted, ChannelStartOutcome.NeedsAttention) || it.channelStartOutcome == prior.outcome)) }
            }.isSuccess
        }
        return when (result) {
            is CompanionHttpResult.Failure -> result
            is CompanionHttpResult.Success -> CompanionHttpResult.Success(RetiredChannelSourceReplacementFacts(result.value.facts(), result.value.channelStartOutcome))
        }
    }
    /** Runtime supplies its independently drained TARGET closure and exact saved retirement bytes. */
    suspend fun retireChannelSourceTargetMetadata(original: CompanionChannelSourceTargetCapture,
        known: ChannelStartReply.Facts, capturedBody: String): CompanionHttpResult<RetiredReceiverFacts> {
        if (!original.matches(known) || !original.matchesTarget(known.receipt, known.targetFailedBeforeEffect))
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return retireChannelSourceTargetMetadata(original, known.receipt, known.targetFailedBeforeEffect, capturedBody)
    }
    /** Lost reply plus renewed Full authority: use the exact factual target from the retired GET. */
    suspend fun retireChannelSourceTargetMetadata(original: CompanionChannelSourceTargetCapture,
        known: RetiredCommandFacts, capturedBody: String): CompanionHttpResult<RetiredReceiverFacts> {
        if (runCatching {
            known.validate()
            require(known.originalAuthSessionId == original.originalAuthSessionId && known.endpoint == RecoveredEndpoint.Receiver &&
                original.matchesRetiredTarget(known.lastReceipt, known.targetFailedBeforeEffect))
        }.isFailure) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return retireChannelSourceTargetMetadata(original, known.lastReceipt, known.targetFailedBeforeEffect, capturedBody)
    }
    private suspend fun retireChannelSourceTargetMetadata(original: CompanionChannelSourceTargetCapture,
        known: CommandReceipt, targetFailure: ReplacementTargetBeforeEffect?, capturedBody: String): CompanionHttpResult<RetiredReceiverFacts> {
        if (original.originalServerOrigin.trimEnd('/') != authority.serverOrigin.trimEnd('/') || authority.serverAuthSessionId == null ||
            original.originalAuthSessionId.value == authority.serverAuthSessionId)
            return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        val request = runCatching { connectedJson.decodeFromString<RetireReceiverCommand>(capturedBody) }.getOrNull()
        val valid = runCatching {
            require(original.matchesRetiredTarget(known, targetFailure) && known.observed == null && known.execution != Execution.Observed && request != null &&
                capturedBody.toByteArray(Charsets.UTF_8).size in 1..65_536 && request.version == 1 &&
                boundaryIdentityValid(request.requestId, request.issuedAt) && request.originalAuthSessionId == original.originalAuthSessionId &&
                request.executionId == known.executionId && request.expected == original.allocatedTarget.fence)
            val source = original.sourceClosure
            require(request.quiescence.dispatchBarrier >= 0 && request.quiescence.drainedThrough == request.quiescence.dispatchBarrier &&
                java.util.UUID.fromString(request.quiescence.witnessId.value).version() == 7 &&
                request.quiescence.witnessId != source.witnessId && request.quiescence.executorInstanceId != source.executorInstanceId)
        }.isSuccess
        if (!valid || request == null) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return post("$CONNECTED/commands/${original.operationId.value}/retire-receiver", capturedBody) {
            runCatching {
                it.validate()
                require(it.operationId == original.operationId && it.requestId == request.requestId && it.witnessId == request.quiescence.witnessId &&
                    it.receipt.sequence >= known.sequence && it.receipt.executionId == request.executionId &&
                    it.receipt.expiresAt == known.expiresAt && it.receipt.acceptedAt == known.acceptedAt &&
                    original.matchesRetiredTarget(it.receipt, it.targetFailedBeforeEffect))
            }.isSuccess
        }
    }
    /** Distinct Full-family factual route after receiver session replacement, never a permit/regrant/replay. */
    suspend fun retiredReceiverNoLoadFacts(originalOrigin: String, originalAuthSessionId: WireUuid,
        known: ChannelStartReply.Facts): CompanionHttpResult<RetiredCommandFacts> {
        if (originalOrigin.trimEnd('/') != authority.serverOrigin.trimEnd('/') || authority.serverAuthSessionId == null ||
            originalAuthSessionId.value == authority.serverAuthSessionId) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
        if (known.outcome !in setOf(ChannelStartOutcome.Waiting, ChannelStartOutcome.Exhausted, ChannelStartOutcome.NeedsAttention) ||
            known.receipt.executionId != null || known.receipt.observed != null || known.targetFailedBeforeEffect != null ||
            !known.validFor(known.receipt.operationId, known.receipt.expected, known.receipt.action))
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.ReadOnly)
        return get("$CONNECTED/commands/${known.receipt.operationId.value}/recovery?original_auth_session_id=${originalAuthSessionId.value}") {
            runCatching { it.validateKnownNoLoad(known); require(it.originalAuthSessionId == originalAuthSessionId && it.endpoint == RecoveredEndpoint.Receiver) }.isSuccess
        }
    }
    suspend fun retiredReceiverFacts(originalServerOrigin: String, originalAuthSessionId: WireUuid,
                                     originalExpected: ExpectedPlayback, originalPermit: ExecutionPermit): CompanionHttpResult<RetiredCommandFacts> {
        if (originalServerOrigin.trimEnd('/') != authority.serverOrigin.trimEnd('/'))
            return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
        if (authority.serverAuthSessionId == null) return failure(CompanionHttpFailure.MissingIdentity, CompanionDelivery.ReadOnly)
        if (originalAuthSessionId.value == authority.serverAuthSessionId) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.ReadOnly)
        return get("$CONNECTED/commands/${originalPermit.operationId.value}/recovery?original_auth_session_id=${originalAuthSessionId.value}") {
            runCatching {
                it.validate()
                require(it.originalAuthSessionId == originalAuthSessionId && it.endpoint == RecoveredEndpoint.Receiver &&
                    matchesOriginalReceiverPermit(originalExpected, originalPermit, it.lastReceipt))
            }.isSuccess
        }
    }
    /** Receipt identity is the immutable submitted expectation, not the later allocated authorization. */
    private fun matchesOriginalReceiverPermit(originalExpected: ExpectedPlayback, permit: ExecutionPermit, receipt: CommandReceipt): Boolean =
        receipt.version == 1 && receipt.sequence > 0 && receipt.operationId == permit.operationId && receipt.executionId == permit.executionId &&
            receipt.action == permit.action && receipt.expected == originalExpected && receipt.observedWitnessPresent()

    /**
     * Factual retirement transport only. Runtime supplies bytes already captured/fsynced in its sole
     * journal after its approved physical drain. No constructor, native witness, retry or new journal here.
     */
    suspend fun retireReceiver(originalServerOrigin: String, operationId: WireUuid, originalExpected: ExpectedPlayback, originalPermit: ExecutionPermit,
                               capturedBody: String): CompanionHttpResult<RetiredReceiverFacts> {
        val request = runCatching { connectedJson.decodeFromString<RetireReceiverCommand>(capturedBody) }.getOrNull()
            ?: return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        val valid = runCatching {
            require(capturedBody.toByteArray(Charsets.UTF_8).size <= 65_536 && request.version == 1)
            require(originalServerOrigin.trimEnd('/') == authority.serverOrigin.trimEnd('/'))
            require(authority.serverAuthSessionId != null && request.originalAuthSessionId.value != authority.serverAuthSessionId)
            require(operationId == originalPermit.operationId && request.executionId == originalPermit.executionId && request.expected == originalPermit.expected.fence)
            request.expected.validate()
            require(request.quiescence.dispatchBarrier >= 0 && request.quiescence.drainedThrough == request.quiescence.dispatchBarrier)
            require(java.util.UUID.fromString(request.quiescence.witnessId.value).version() == 7)
            val created = CompanionRequestIdentity.timestamp(request.requestId.value)
            require(java.time.Duration.between(created, Instant.parse(request.issuedAt)).toMillis() in -1000..1000)
        }.isSuccess
        if (!valid) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return post("$CONNECTED/commands/${operationId.value}/retire-receiver", capturedBody) { facts ->
            runCatching {
                facts.validate()
                require(facts.operationId == operationId && facts.requestId == request.requestId && facts.witnessId == request.quiescence.witnessId)
                require(matchesOriginalReceiverPermit(originalExpected, originalPermit, facts.receipt))
            }.isSuccess
        }
    }
    private fun validDelivery(delivery: CommandDelivery): Boolean = runCatching {
        require(delivery.eventSequence > 0 && delivery.receipt.version == 1 && delivery.receipt.sequence > 0)
        delivery.receipt.expected.fence.validate(); delivery.receipt.expected.context?.validate()
        require(delivery.receipt.expected.snapshotSequence > 0 && delivery.payloadDigest.length == 64 && delivery.payloadDigest.all { it in "0123456789abcdef" })
    }.isSuccess
    private fun matchesDelivery(delivery: CommandDelivery, receipt: CommandReceipt): Boolean =
        receipt.version == 1 && receipt.operationId == delivery.receipt.operationId && receipt.sequence >= delivery.receipt.sequence &&
            receipt.expected == delivery.receipt.expected && receipt.action == delivery.receipt.action &&
            receipt.observedWitnessPresent()

    private fun boundaryAllowed() = capabilities?.let { it.commandLifecycle && it.queue && ContextKind.Ordinary in it.contexts &&
        setOf(ActionKind.PlaySelected, ActionKind.QueueMove, ActionKind.QueueRemove).all { action -> action in it.actions } } == true
    private fun transferAllowed() = capabilities?.let { it.commandLifecycle && it.queue && it.transfer && ActionKind.Transfer in it.actions } == true
    suspend fun prepareSeparatePlayback(request: SubmitSeparatePlayback, frame: CompanionSeparatePlaybackFrame): CompanionHttpResult<PreparedConnectedCommand> = withContext(io) {
        if (!reliableControllerAvailable() || !binding.current() || frame.authority != authority || frame.receiver.incarnation != request.command.expected.fence.incarnation.value ||
            frame.expected != request.command.expected || frame.blockerOperationId != request.blockerOperationId || frame.blockerSequence != request.expectedBlockerSequence ||
            !request.acknowledgePreviousOutputMayContinue || request.command.expected.context != null ||
            (request.command.action as? Action.PlaySelected)?.placement != com.ferrex.android.core.companion.wire.Placement.Now ||
            runCatching { validateRequest(request.command) }.isFailure) return@withContext failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        try {
            val body = connectedJson.encodeToString(request)
            journal.prepare(authority, connectedJson.encodeToString(request.command), request.command, receiver = frame.receiver, separateBody = body)
            if (!binding.current()) failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
            else CompanionHttpResult.Success(PreparedConnectedCommand.create(authority, request.command, body, request))
        } catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.NotDispatched) }
    }
    suspend fun playbackSession(grant: ConnectedGrant, timeoutMillis: Long = 5_000): CompanionHttpResult<PlaybackSession?> {
        if (sessionProjectionAvailable()) return when (val read = selectedPlayback(grant, timeoutMillis)) {
            is CompanionHttpResult.Success -> CompanionHttpResult.Success(read.value.projection.session)
            is CompanionHttpResult.Failure -> read
        }
        if (capabilities?.reliableTransferVersion != 2) return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.ReadOnly)
        return getBounded("$CONNECTED/grants/${grant.grantId.value}/session", timeoutMillis) { session ->
            session == null || runCatching { session.validate(); require(session.ownerIncarnation == grant.targetIncarnation) }.isSuccess
        }
    }
    suspend fun registerReceiverExecutor(receiver: ReceiverKey, request: RegisterReceiverExecutor): CompanionHttpResult<RegisterReceiverExecutor> {
        if (!ownBoundary(receiver) || capabilities?.reliableTransferVersion != 2 || request.reliableTransferVersion != 2 ||
            !boundaryIdentityValid(request.requestId, request.issuedAt) ||
            request.passiveQuiescenceVersion?.let { it != 1 || !passiveQuiescenceAvailable() } == true)
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return post("$CONNECTED/receivers/${receiver.incarnation}/executor", connectedJson.encodeToString(request)) {
            it == request
        }
    }
    suspend fun receiverAuthority(receiver: ReceiverKey, timeoutMillis: Long = 5_000): CompanionHttpResult<ReceiverPlaybackAuthority> {
        if (sessionProjectionAvailable()) return when (val read = receiverPlayback(receiver, timeoutMillis)) {
            is CompanionHttpResult.Success -> CompanionHttpResult.Success(read.value.projection.authority())
            is CompanionHttpResult.Failure -> read
        }
        return readReceiverAuthority(receiver, timeoutMillis)
    }
    /** A matched local-event acknowledgement precedes the new native observation. Only this
     * transition reads current authority independently; ordinary reads keep the session projection. */
    internal suspend fun receiverAuthorityAfterLocalEvent(receiver: ReceiverKey, acknowledgedEpoch: Long,
        timeoutMillis: Long = 5_000): CompanionHttpResult<ReceiverPlaybackAuthority> {
        if (acknowledgedEpoch <= 0) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.ReadOnly)
        return readReceiverAuthority(receiver, timeoutMillis, acknowledgedEpoch)
    }
    private suspend fun readReceiverAuthority(receiver: ReceiverKey, timeoutMillis: Long,
        expectedEpoch: Long? = null): CompanionHttpResult<ReceiverPlaybackAuthority> {
        if (!ownBoundary(receiver) || !reliableControllerAvailable()) return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.ReadOnly)
        return getBounded("$CONNECTED/receivers/${receiver.incarnation}/authority", timeoutMillis) {
            it.incarnation.value == receiver.incarnation && it.controlEpoch >= 0 && (expectedEpoch == null || it.controlEpoch == expectedEpoch) &&
                (it.session?.ownershipRevision ?: 1) > 0 && (it.session == null || it.context != null)
        }
    }
    suspend fun stoppedReceiver(receiver: ReceiverKey, request: StoppedReceiverPlayback, timeoutMillis: Long = 5_000): CompanionHttpResult<ReceiverPlaybackAuthority> {
        if (!ownBoundary(receiver) || !reliableControllerAvailable() || request.version != 1 ||
            !boundaryIdentityValid(request.requestId, request.issuedAt) || request.expected.incarnation.value != receiver.incarnation ||
            request.snapshot.fence.incarnation != request.expected.incarnation || request.snapshot.fence.controlEpoch != request.expected.controlEpoch + 1 ||
            request.snapshot.fence.localGeneration <= request.expected.localGeneration || request.snapshot.context != null ||
            request.snapshot.state != RuntimeState.Idle || request.closedExecutor.dispatchBarrier != request.closedExecutor.drainedThrough)
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return postBounded("$CONNECTED/receivers/${receiver.incarnation}/stopped", connectedJson.encodeToString(request), timeoutMillis) {
            it.incarnation.value == receiver.incarnation && it.controlEpoch == request.expected.controlEpoch + 1 && it.session == null && it.context == null
        }
    }
    suspend fun transferPreflight(receiver: ReceiverKey, delivery: TransferDelivery): CompanionHttpResult<TransferPreflightDescriptor> {
        if (delivery.request.version != 2 || !transferDeliveryValid(receiver, delivery, true))
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.ReadOnly)
        return get("$CONNECTED/transfers/${delivery.request.operationId.value}/preflight") { runCatching { it.validateFor(delivery) }.isSuccess }
    }
    @kotlinx.serialization.Serializable
    private data class SilentTicket(@kotlinx.serialization.SerialName("access_token") val accessToken: String,
        @kotlinx.serialization.SerialName("expires_in") val expiresIn: Long = 0,
        @kotlinx.serialization.SerialName("playback_defaults") val playbackDefaults: com.ferrex.android.core.playback.PlaybackDefaults? = null)
    internal suspend fun silentTransferStream(delivery: TransferDelivery, descriptor: TransferPreflightDescriptor): CompanionHttpResult<TransferSilentStream> {
        if (!reliableAvailable() || runCatching { descriptor.validateFor(delivery) }.isFailure)
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.ReadOnly)
        val ticket = get<SilentTicket>(descriptor.ticketPath) { it.accessToken.isNotBlank() && it.expiresIn > 0 }
        if (ticket is CompanionHttpResult.Failure) return ticket
        if (!binding.current()) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
        return CompanionHttpResult.Success(TransferSilentStream(binding.request(descriptor.streamPath).build().url.toString(),
            (ticket as CompanionHttpResult.Success).value.accessToken, binding::current, ticket.value.playbackDefaults))
    }
    suspend fun restoreTransferSource(receiver: ReceiverKey, delivery: TransferDelivery, capturedBody: String): CompanionHttpResult<TransferReturnAuthorizationResult> {
        val packet = runCatching { connectedJson.decodeFromString<RestoreTransferSource>(capturedBody) }.getOrNull()
        if (!reliableAvailable() || packet == null || !transferDeliveryValid(receiver, delivery, false) ||
            !boundaryIdentityValid(packet.requestId, packet.issuedAt) || packet.runtime.context != null || packet.runtime.state != RuntimeState.Idle ||
            packet.runtime.fence.incarnation.value != receiver.incarnation || packet.expectedSequence < delivery.receipt.sequence)
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        val reply = post<TransferSourceReturnReply>("$CONNECTED/transfers/${delivery.request.operationId.value}/restore-source", capturedBody) { result ->
            runCatching {
                val receipt = when (result) { is TransferSourceReturnReply.Prepare -> result.receipt; is TransferSourceReturnReply.Facts -> result.receipt }
                require(transferReceiptMatches(delivery, receipt))
                if (result is TransferSourceReturnReply.Prepare) {
                    val permit = result.permit; permit.reliable.validate()
                    require(permit.operationId == delivery.request.operationId && permit.successorOperationId != permit.operationId &&
                        permit.executionId == receipt.reliable?.compensation?.executionId && permit.successorOperationId == receipt.reliable.compensation?.operationId &&
                        permit.expected == packet.runtime.expected() && permit.reliable == receipt.reliable &&
                        permit.reliable.session.ownerIncarnation.value == receiver.incarnation &&
                        permit.reliable.session.ownerClientDeviceId.value == authority.controllerClientDeviceId &&
                        permit.reliable.desiredState == delivery.receipt.reliable?.desiredState &&
                        permit.reliable.trackPreferences == delivery.receipt.reliable?.trackPreferences &&
                        permit.prepared.validForTransfer(delivery.request.source.expected.context, authority.controllerClientDeviceId) &&
                        Instant.parse(permit.expiresAt) > Instant.parse(packet.issuedAt) && Instant.parse(permit.expiresAt) <= Instant.parse(delivery.request.expiresAt))
                }
            }.isSuccess
        }
        if (reply is CompanionHttpResult.Failure) return reply
        if (!isCurrent()) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.Uncertain)
        return CompanionHttpResult.Success(when (val value = (reply as CompanionHttpResult.Success).value) {
            is TransferSourceReturnReply.Facts -> TransferReturnAuthorizationResult.Facts(value.receipt)
            is TransferSourceReturnReply.Prepare -> TransferReturnAuthorizationResult.Prepared(value.receipt,
                FreshTransferReturnAuthorization.captured(authority, receiver, delivery, capturedBody, value.permit, value.receipt, binding::current))
        })
    }
    suspend fun observeTransferSourceReturn(receiver: ReceiverKey, delivery: TransferDelivery, permit: TransferSourceReturnPermit,
        capturedBody: String): CompanionHttpResult<TransferReceipt> {
        val packet = runCatching { connectedJson.decodeFromString<ObservedCommand>(capturedBody) }.getOrNull()
        if (packet == null || !transferDeliveryValid(receiver, delivery, false) || packet.executionId != permit.executionId ||
            packet.snapshot.fence != permit.expected.fence || !packet.snapshot.advancesExpectedCursor(permit.expected.snapshotSequence) ||
            packet.snapshot.state != permit.reliable.desiredState || packet.snapshot.context != permit.prepared.boundaryContext() ||
            packet.effect != ObservedEffect.Started(packet.snapshot.context!!, packet.snapshot.position))
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return post("$CONNECTED/transfers/${delivery.request.operationId.value}/source-returned", capturedBody) {
            transferReceiptMatches(delivery, it) && it.reliable?.compensation?.executionId == permit.executionId &&
                it.reliable.compensation?.state == CompensationState.Observed && it.reliable.session.context == packet.snapshot.context
        }
    }
    suspend fun cancelUnpreparedTransfer(receiver: ReceiverKey, delivery: TransferDelivery, receipt: TransferReceipt): CompanionHttpResult<TransferReceipt> {
        if (delivery.request.version != 2 || !transferDeliveryValid(receiver, delivery, true) || !transferReceiptMatches(delivery, receipt) ||
            receipt.state != TransferState.Accepted || receipt.sourceExecutionId != null || receipt.ownershipCommitted || receipt.reliable?.destinationReady != false)
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return post("$CONNECTED/transfers/${delivery.request.operationId.value}/cancel", connectedJson.encodeToString(CancelCommand(receipt.sequence))) {
            transferReceiptMatches(delivery, it) && it.state == TransferState.Cancelled && !it.ownershipCommitted && it.sourceExecutionId == null
        }
    }
    suspend fun readyTransferDestination(receiver: ReceiverKey, delivery: TransferDelivery, capturedBody: String): CompanionHttpResult<TransferReceipt> {
        val packet = runCatching { connectedJson.decodeFromString<ReadyTransferDestination>(capturedBody) }.getOrNull()
            ?: return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        if (delivery.request.version != 2 || !transferDeliveryValid(receiver, delivery, true) ||
            !boundaryIdentityValid(packet.requestId, packet.issuedAt) || capturedBody.toByteArray().size > 65_536)
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return post("$CONNECTED/transfers/${delivery.request.operationId.value}/destination-ready", capturedBody) {
            transferReceiptMatches(delivery, it) && it.reliable?.destinationReady == true
        }
    }
    suspend fun closePreviousExecutor(receiver: ReceiverKey, request: ClosePreviousExecutor): CompanionHttpResult<ExecutorClosureFacts> {
        if (!ownBoundary(receiver) || capabilities?.reliableTransferVersion != 2 || request.version != 1 ||
            request.previousIncarnation != request.expected.incarnation || request.previousIncarnation.value == receiver.incarnation ||
            !boundaryIdentityValid(request.requestId, request.issuedAt)) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return post("$CONNECTED/receivers/${receiver.incarnation}/close-previous-executor", connectedJson.encodeToString(request)) {
            it.authorityRetired && it.requiresFreshSelection && it.retiredOperations >= 0
        }
    }
    suspend fun reconcilePreviousExecutor(receiver: ReceiverKey, request: ReconcileExecutorClosure): CompanionHttpResult<ExecutorClosureReconciliation> {
        if (!ownBoundary(receiver) || !reliableControllerAvailable() || !boundaryIdentityValid(request.requestId, request.issuedAt) ||
            request.originalRequest.previousIncarnation == request.originalEndpointIncarnation)
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return post("$CONNECTED/receivers/${receiver.incarnation}/reconcile-previous-executor", connectedJson.encodeToString(request)) { result ->
            when (result) {
                is ExecutorClosureReconciliation.Facts -> result.facts.authorityRetired && result.facts.requiresFreshSelection
                is ExecutorClosureReconciliation.Fenced -> result.originalRequestId == request.originalRequest.requestId &&
                    result.previousIncarnation == request.originalRequest.previousIncarnation && result.originalEndpointIncarnation == request.originalEndpointIncarnation &&
                    result.currentIncarnation.value == receiver.incarnation && result.replacementRequired && request.replacement == null
            }
        }
    }
    suspend fun prepareReliableTransfer(original: SubmitReliableTransfer, source: ReceiverKey? = null,
        destination: ReceiverKey? = null): CompanionHttpResult<PreparedConnectedTransfer> = withContext(io) {
        if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        if (!transferAllowed() || !reliableControllerAvailable()) return@withContext failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        if (runCatching { original.validate() }.isFailure || authority.serverAuthSessionId == null || authority.controllerDeviceSessionId == null || authority.controllerClientDeviceId == null)
            return@withContext failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        try {
            val body = connectedJson.encodeToString(original); require(body.toByteArray(Charsets.UTF_8).size <= 65_536)
            journal.prepareTransfer(authority, original.transfer, connectedJson.encodeToString(original.transfer), source, destination, body)
            if (!binding.current()) failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
            else CompanionHttpResult.Success(PreparedConnectedTransfer.captured(authority, original.transfer, body, original))
        } catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.NotDispatched) }
    }
    suspend fun prepareTransfer(original: SubmitTransfer, source: ReceiverKey? = null,
        destination: ReceiverKey? = null): CompanionHttpResult<PreparedConnectedTransfer> = withContext(io) {
        if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        if (!transferAllowed()) return@withContext failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        if (reliablePlaybackRequested || original.version != 1 || runCatching { original.validate() }.isFailure || authority.serverAuthSessionId == null || authority.controllerDeviceSessionId == null || authority.controllerClientDeviceId == null)
            return@withContext failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        try {
            val body = connectedJson.encodeToString(original); require(body.toByteArray(Charsets.UTF_8).size <= 65_536)
            journal.prepareTransfer(authority, original, body, source, destination)
            if (!binding.current()) failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
            else CompanionHttpResult.Success(PreparedConnectedTransfer.captured(authority, original, body))
        } catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.NotDispatched) }
    }
    suspend fun submitTransfer(prepared: PreparedConnectedTransfer): CompanionHttpResult<TransferReceipt> {
        if (!binding.current() || prepared.authority != authority) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        if (!transferAllowed() || prepared.reliable != null && capabilities?.reliableTransferVersion != 2) return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        if (!prepared.consumed.compareAndSet(false, true)) return failure(CompanionHttpFailure.AlreadyConsumed, CompanionDelivery.NotDispatched)
        try {
            withContext(io) { journal.transferTransition(authority, prepared.original.operationId, CompanionJournalPhase.DispatchIntent) }
            val result = post<TransferReceipt>(if (prepared.reliable != null) "$CONNECTED/moves" else "$CONNECTED/transfers", prepared.body) { runCatching { it.validateFor(prepared.original) }.isSuccess }
            // A definite pre-effect refusal must not become unresolved transfer
            // ownership on restart. Transport uncertainty still requires readback.
            val phase = if (result is CompanionHttpResult.Failure && result.delivery in
                setOf(CompanionDelivery.NotDispatched, CompanionDelivery.Rejected)) CompanionJournalPhase.Settled else CompanionJournalPhase.Uncertain
            val known = withContext(io) { journal.transferTransition(authority, prepared.original.operationId, phase,
                (result as? CompanionHttpResult.Success)?.value) }
            if (result is CompanionHttpResult.Failure) return result
            if (!binding.current()) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.Uncertain)
            return CompanionHttpResult.Success(requireNotNull(known))
        } catch (cancelled: CancellationException) {
            withContext(NonCancellable + io) { runCatching { journal.transferTransition(authority, prepared.original.operationId, CompanionJournalPhase.Uncertain) } }
            throw cancelled
        } catch (_: CompanionJournalConflict) { return failure(CompanionHttpFailure.InvalidResponse, CompanionDelivery.Uncertain) }
        catch (_: Exception) { return failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.Uncertain) }
    }
    suspend fun recoverTransfers(): CompanionHttpResult<List<RecoveredCompanionTransfer>> = withContext(io) {
        if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
        try { CompanionHttpResult.Success(journal.recoverTransfers(authority)) }
        catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.ReadOnly) }
    }
    private fun originalTransferScope(original: RecoveredCompanionTransfer) = binding.current() && original.authority.recoveryScope == authority.recoveryScope &&
        original.originalDeviceSessionId.value == authority.controllerDeviceSessionId && original.originalClientDeviceId.value == authority.controllerClientDeviceId
    suspend fun transferFacts(original: RecoveredCompanionTransfer): CompanionHttpResult<TransferReceipt> {
        if (!originalTransferScope(original) || original.originalAuthSessionId.value != authority.serverAuthSessionId)
            return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
        val result = get<TransferReceipt>("$CONNECTED/transfers/${original.operationId.value}") { runCatching { it.validateFor(original.original) }.isSuccess }
        if (result is CompanionHttpResult.Failure) return result
        return try {
            val known = withContext(io) { journal.transferTransition(authority, original.operationId, CompanionJournalPhase.Uncertain, (result as CompanionHttpResult.Success).value) }
            if (!binding.current()) failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly) else CompanionHttpResult.Success(requireNotNull(known))
        } catch (_: CompanionJournalConflict) { failure(CompanionHttpFailure.InvalidResponse, CompanionDelivery.ReadOnly) }
        catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.ReadOnly) }
    }
    suspend fun retiredTransferFacts(original: RecoveredCompanionTransfer): CompanionHttpResult<RetiredTransferFacts> {
        if (!originalTransferScope(original) || authority.serverAuthSessionId == null || original.originalAuthSessionId.value == authority.serverAuthSessionId)
            return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
        val result = retiredTransferEndpointFacts(original.authority.serverOrigin, original.originalAuthSessionId, original.original, TransferEndpointRole.Controller)
        if (result is CompanionHttpResult.Failure) return result
        return try {
            val facts = withContext(io) { journal.retireTransfer(authority, original, (result as CompanionHttpResult.Success).value) }
            if (!binding.current()) failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly) else CompanionHttpResult.Success(facts)
        } catch (_: CompanionJournalConflict) { failure(CompanionHttpFailure.InvalidResponse, CompanionDelivery.ReadOnly) }
        catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.ReadOnly) }
    }
    suspend fun retiredTransferEndpointFacts(originalOrigin: String, originalSession: WireUuid, original: SubmitTransfer,
        role: TransferEndpointRole): CompanionHttpResult<RetiredTransferFacts> {
        if (originalOrigin.trimEnd('/') != authority.serverOrigin.trimEnd('/') || authority.serverAuthSessionId == null || originalSession.value == authority.serverAuthSessionId)
            return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
        return get("$CONNECTED/transfers/${original.operationId.value}/recovery?original_auth_session_id=${originalSession.value}") {
            runCatching { it.validateFor(original); require(it.originalAuthSessionId == originalSession && it.endpoint == role) }.isSuccess
        }
    }
    private fun transferDeliveryValid(receiver: ReceiverKey, delivery: TransferDelivery, destination: Boolean): Boolean = ownBoundary(receiver) && runCatching {
        val expected = if (destination) delivery.request.destination.expected else delivery.request.source.expected
        require(expected.fence.incarnation.value == receiver.incarnation)
        delivery.validateFor(expected.fence, destination)
    }.isSuccess
    private fun transferReceiptMatches(delivery: TransferDelivery, receipt: TransferReceipt): Boolean = runCatching {
        receipt.validateFor(delivery.request)
        require(receipt.destinationOperationId == delivery.receipt.destinationOperationId && receipt.sequence >= delivery.receipt.sequence)
    }.isSuccess
    /** Runtime's original delivered pair GET, without a sender journal or renewed execution authority. */
    suspend fun receiverTransferFacts(originalOrigin: String, originalSession: WireUuid,
        original: TransferDelivery): CompanionHttpResult<TransferReceipt> {
        if (originalOrigin.trimEnd('/') != authority.serverOrigin.trimEnd('/') || originalSession.value != authority.serverAuthSessionId)
            return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
        if (runCatching { original.request.validate(); original.receipt.validateFor(original.request) }.isFailure)
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.ReadOnly)
        return get("$CONNECTED/transfers/${original.request.operationId.value}") { transferReceiptMatches(original, it) }
    }
    suspend fun transferEvents(receiver: ReceiverKey, after: Long): CompanionHttpResult<TransferEventPage> {
        if (!ownBoundary(receiver) || after < 0) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.ReadOnly)
        return get("$CONNECTED/receivers/${receiver.incarnation}/transfers?after=$after") { page ->
            page.nextSequence >= after && page.events.size <= (capabilities?.maxEventPage ?: 64) &&
                page.events.map { it.sequence }.distinct().size == page.events.size &&
                page.events.zipWithNext().all { (a, b) -> a.sequence < b.sequence } && page.events.all { event ->
                    event.sequence > after && event.sequence <= page.nextSequence &&
                        transferDeliveryValid(receiver, event.delivery, event.delivery.endpointOperationId == event.delivery.receipt.destinationOperationId)
                }
        }
    }
    suspend fun acknowledgeTransferDelivery(receiver: ReceiverKey, delivery: TransferDelivery): CompanionHttpResult<TransferReceipt> {
        val destination = delivery.endpointOperationId == delivery.receipt.destinationOperationId
        if (!transferDeliveryValid(receiver, delivery, destination)) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return post("$CONNECTED/transfers/${delivery.endpointOperationId.value}/delivered", connectedJson.encodeToString(AcknowledgeDelivery(delivery.payloadDigest))) {
            transferReceiptMatches(delivery, it)
        }
    }
    /** Caller persisted this exact authorizer packet. Only first Quiesce can reach the native executor. */
    suspend fun authorizeTransferSource(receiver: ReceiverKey, delivery: TransferDelivery,
                                        capturedBody: String): CompanionHttpResult<TransferSourceAuthorizationResult> {
        if (!transferAllowed()) return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        val packet = runCatching { connectedJson.decodeFromString<AuthorizeTransferSource>(capturedBody) }.getOrNull()
        val valid = runCatching {
            require(packet != null && capturedBody.toByteArray(Charsets.UTF_8).size <= 65_536 && transferDeliveryValid(receiver, delivery, false) &&
                boundaryIdentityValid(packet.requestId, packet.issuedAt))
            packet.snapshot.validate()
            require(packet.snapshot.fence == delivery.request.source.expected.fence && transferContextCompatible(delivery.request.source.expected.context, packet.snapshot.context) &&
                packet.snapshot.reachesExpectedCursor(delivery.request.source.expected.snapshotSequence) && packet.snapshot.state in setOf(RuntimeState.Playing, RuntimeState.Paused) &&
                ActionKind.Transfer in packet.snapshot.capabilities.actions)
        }.isSuccess
        if (!valid || packet == null) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        val result = post<TransferReply>("$CONNECTED/transfers/${delivery.request.operationId.value}/authorize-source", capturedBody) {
            runCatching {
                require(transferReceiptMatches(delivery, it.receipt()))
                when (it) {
                    is TransferReply.Quiesce -> require(!it.receipt.ownershipCommitted && it.receipt.state == TransferState.SourcePauseAuthorized &&
                        it.permit.operationId == delivery.request.operationId && it.permit.executionId == it.receipt.sourceExecutionId &&
                        it.permit.expected == packet.snapshot.expected() && Instant.parse(it.permit.expiresAt) > Instant.parse(packet.issuedAt) &&
                        Instant.parse(it.permit.expiresAt) <= Instant.parse(delivery.request.expiresAt))
                    is TransferReply.Facts -> Unit
                    is TransferReply.Prepare -> error("Source cannot load a destination")
                }
            }.isSuccess
        }
        if (result is CompanionHttpResult.Failure) return result
        if (!binding.current()) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.Uncertain)
        return CompanionHttpResult.Success(when (val reply = (result as CompanionHttpResult.Success).value) {
            is TransferReply.Quiesce -> TransferSourceAuthorizationResult.Quiesce(reply.receipt,
                FreshTransferSourceAuthorization.captured(authority, receiver, delivery, capturedBody, reply.permit, reply.receipt, binding::current))
            else -> TransferSourceAuthorizationResult.Facts(reply.receipt())
        })
    }
    suspend fun quiesceTransferSource(receiver: ReceiverKey, delivery: TransferDelivery, permit: TransferQuiescePermit,
                                     capturedBody: String): CompanionHttpResult<TransferReceipt> {
        val packet = runCatching { connectedJson.decodeFromString<QuiescedTransferSource>(capturedBody) }.getOrNull()
        val valid = runCatching {
            require(packet != null && capturedBody.toByteArray(Charsets.UTF_8).size <= 65_536 && transferDeliveryValid(receiver, delivery, false) &&
                boundaryIdentityValid(packet.requestId, packet.issuedAt) && permit.operationId == delivery.request.operationId && packet.executionId == permit.executionId)
            packet.snapshot.validate()
            require(packet.sourceQueueRevision == delivery.request.source.expectedQueueRevision && packet.snapshot.fence == permit.expected.fence &&
                transferContextCompatible(permit.expected.context, packet.snapshot.context) && packet.snapshot.advancesExpectedCursor(permit.expected.snapshotSequence) && packet.snapshot.state == RuntimeState.Paused &&
                packet.closedExecutor.dispatchBarrier >= 0 && packet.closedExecutor.dispatchBarrier == packet.closedExecutor.drainedThrough &&
                java.util.UUID.fromString(packet.closedExecutor.witnessId.value).version() == 7 && packet.validHeartbeat())
        }.isSuccess
        if (!valid || packet == null) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return post("$CONNECTED/transfers/${delivery.request.operationId.value}/source-quiesced", capturedBody) {
            transferReceiptMatches(delivery, it) && it.sourceExecutionId == permit.executionId &&
                it.state == TransferState.SourcePausedObserved && !it.ownershipCommitted
        }
    }
    suspend fun prepareTransferDestination(receiver: ReceiverKey, delivery: TransferDelivery,
                                           capturedBody: String): CompanionHttpResult<TransferDestinationAuthorizationResult> {
        if (!transferAllowed()) return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        val packet = runCatching { connectedJson.decodeFromString<PrepareTransferDestination>(capturedBody) }.getOrNull()
        val valid = runCatching {
            require(packet != null && capturedBody.toByteArray(Charsets.UTF_8).size <= 65_536 && transferDeliveryValid(receiver, delivery, true) &&
                boundaryIdentityValid(packet.requestId, packet.issuedAt))
            packet.runtime.validate()
            val original = delivery.request.destination.expected
            require(packet.runtime.state == RuntimeState.Idle && packet.runtime.context == null && packet.runtime.position == null &&
                packet.runtime.fence.incarnation == original.fence.incarnation && packet.runtime.fence.controlEpoch == original.fence.controlEpoch &&
                packet.runtime.fence.localGeneration > original.fence.localGeneration && packet.runtime.advancesExpectedCursor(original.snapshotSequence) &&
                ActionKind.Transfer in packet.runtime.capabilities.actions)
        }.isSuccess
        if (!valid || packet == null) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        val result = post<TransferReply>("$CONNECTED/transfers/${delivery.request.operationId.value}/prepare-destination", capturedBody) {
            runCatching {
                require(transferReceiptMatches(delivery, it.receipt()))
                when (it) {
                    is TransferReply.Prepare -> {
                        require(it.receipt.ownershipCommitted && it.receipt.state == TransferState.DestinationStartAuthorized &&
                            it.permit.operationId == delivery.request.operationId && it.permit.destinationOperationId == delivery.receipt.destinationOperationId &&
                            it.permit.executionId == it.receipt.destinationExecutionId && it.permit.expected == packet.runtime.expected() &&
                            it.permit.reliable == it.receipt.reliable &&
                            Instant.parse(it.permit.expiresAt) > Instant.parse(packet.issuedAt) && Instant.parse(it.permit.expiresAt) <= Instant.parse(delivery.request.expiresAt))
                        require(it.permit.prepared.validForTransfer(delivery.request.source.expected.context, authority.controllerClientDeviceId) &&
                            it.permit.prepared.boundaryContext().contextKind() in packet.runtime.capabilities.contexts)
                    }
                    is TransferReply.Facts -> Unit
                    is TransferReply.Quiesce -> error("Destination cannot quiesce the source")
                }
            }.isSuccess
        }
        if (result is CompanionHttpResult.Failure) return result
        if (!binding.current()) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.Uncertain)
        return CompanionHttpResult.Success(when (val reply = (result as CompanionHttpResult.Success).value) {
            is TransferReply.Prepare -> TransferDestinationAuthorizationResult.Prepared(reply.receipt,
                FreshTransferDestinationAuthorization.captured(authority, receiver, delivery, capturedBody, reply.permit, reply.receipt, binding::current))
            else -> TransferDestinationAuthorizationResult.Facts(reply.receipt())
        })
    }
    suspend fun observeTransferDestination(receiver: ReceiverKey, delivery: TransferDelivery, permit: TransferDestinationPermit,
                                           capturedBody: String): CompanionHttpResult<TransferReceipt> {
        val packet = runCatching { connectedJson.decodeFromString<ObservedCommand>(capturedBody) }.getOrNull()
        val valid = runCatching {
            require(packet != null && capturedBody.toByteArray(Charsets.UTF_8).size <= 65_536 && transferDeliveryValid(receiver, delivery, true) &&
                permit.operationId == delivery.request.operationId && permit.destinationOperationId == delivery.receipt.destinationOperationId && packet.executionId == permit.executionId)
            packet.snapshot.validate()
            val context = permit.prepared.boundaryContext(); val started = packet.effect as? ObservedEffect.Started ?: error("Actual Started required")
            require(packet.snapshot.fence == permit.expected.fence && packet.snapshot.advancesExpectedCursor(permit.expected.snapshotSequence) &&
                packet.snapshot.context == context && started.context == context && started.firstPosition == packet.snapshot.position &&
                packet.snapshot.state in setOf(RuntimeState.Playing, RuntimeState.Paused) &&
                (permit.reliable == null || packet.snapshot.state == permit.reliable.desiredState))
            if (context !is PlaybackContext.Ordinary) require(packet.progress == null)
        }.isSuccess
        if (!valid || packet == null) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return post("$CONNECTED/transfers/${delivery.request.operationId.value}/observed", capturedBody) {
            transferReceiptMatches(delivery, it) && it.ownershipCommitted && it.state == TransferState.DestinationStarted &&
                it.destinationExecutionId == permit.executionId && it.observed == packet.effect
        }
    }
    suspend fun reportTransferSourceFailure(receiver: ReceiverKey, delivery: TransferDelivery, permit: TransferQuiescePermit,
        capturedBody: String): CompanionHttpResult<TransferReceipt> {
        if (permit.operationId != delivery.request.operationId) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return reportTransferFailure(receiver, delivery, false, permit.executionId, permit.expected.fence, capturedBody)
    }
    suspend fun reportTransferDestinationFailure(receiver: ReceiverKey, delivery: TransferDelivery, permit: TransferDestinationPermit,
        capturedBody: String): CompanionHttpResult<TransferReceipt> {
        if (permit.operationId != delivery.request.operationId || permit.destinationOperationId != delivery.receipt.destinationOperationId)
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return reportTransferFailure(receiver, delivery, true, permit.executionId, permit.expected.fence, capturedBody)
    }
    private suspend fun reportTransferFailure(receiver: ReceiverKey, delivery: TransferDelivery, destination: Boolean,
        execution: WireUuid, expected: ReceiverFence, capturedBody: String): CompanionHttpResult<TransferReceipt> {
        val packet = runCatching { connectedJson.decodeFromString<ReportFailure>(capturedBody) }.getOrNull()
        if (packet == null || capturedBody.toByteArray(Charsets.UTF_8).size > 65_536 || packet.executionId != execution || !transferDeliveryValid(receiver, delivery, destination))
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        val path = if (destination) "destination-failed" else "source-failed"
        return post("$CONNECTED/transfers/${delivery.request.operationId.value}/$path", capturedBody) {
            runCatching {
                require(transferReceiptMatches(delivery, it) && it.observed == null)
                val fact = if (destination) it.targetFailedBeforeEffect else it.sourceFailedBeforeEffect
                require((if (destination) it.destinationExecutionId else it.sourceExecutionId) == execution)
                if (packet.kind == FailureKind.BeforeEffect) require(fact == ReplacementTargetBeforeEffect(execution, expected))
                if (destination) require(it.ownershipCommitted && it.state == TransferState.DestinationStartUnknown)
                else require(!it.ownershipCommitted && it.state in if (packet.kind == FailureKind.BeforeEffect)
                    setOf(TransferState.Cancelled, TransferState.Superseded) else setOf(TransferState.SourcePauseUnknown))
            }.isSuccess
        }
    }
    /** Source-role cancellation preserves the original transfer identity and never dispatches native work. */
    suspend fun cancelReceiverTransfer(delivery: TransferDelivery, prior: TransferReceipt): CompanionHttpResult<TransferReceipt> {
        if (!isCurrent() || !transferReceiptMatches(delivery, prior) || prior.ownershipCommitted || prior.state != TransferState.SourcePausedObserved)
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return post("$CONNECTED/transfers/${delivery.request.operationId.value}/cancel", connectedJson.encodeToString(CancelCommand(prior.sequence))) {
            runCatching { it.validateFor(delivery.request); require(it.operationId == delivery.request.operationId &&
                !it.ownershipCommitted && it.state == TransferState.Cancelled) }.isSuccess
        }
    }
    suspend fun cancelTransfer(original: RecoveredCompanionTransfer, capturedBody: String): CompanionHttpResult<TransferReceipt> {
        if (!originalTransferScope(original) || original.originalAuthSessionId.value != authority.serverAuthSessionId)
            return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        val packet = runCatching { connectedJson.decodeFromString<CancelCommand>(capturedBody) }.getOrNull()
        val prior = original.lastReceipt
        if (packet == null || capturedBody.toByteArray(Charsets.UTF_8).size > 65_536 || prior == null || packet.expectedSequence != prior.sequence || prior.ownershipCommitted ||
            prior.sourceExecutionId != null && prior.sourceFailedBeforeEffect == null && prior.state != TransferState.SourcePausedObserved)
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        val result = post<TransferReceipt>("$CONNECTED/transfers/${original.operationId.value}/cancel", capturedBody) {
            runCatching { it.validateFor(original.original); require(!it.ownershipCommitted && it.state in setOf(TransferState.Cancelled, TransferState.Superseded)) }.isSuccess
        }
        if (result is CompanionHttpResult.Failure) return result
        return try {
            val known = withContext(io) { journal.transferTransition(authority, original.operationId, CompanionJournalPhase.Uncertain, (result as CompanionHttpResult.Success).value) }
            if (!binding.current()) failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.Uncertain) else CompanionHttpResult.Success(requireNotNull(known))
        } catch (_: CompanionJournalConflict) { failure(CompanionHttpFailure.InvalidResponse, CompanionDelivery.Uncertain) }
        catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.Uncertain) }
    }
    /** Runtime owns exact packet/actual join. Receiver Full-family role is immutable on read and POST. */
    suspend fun retireTransferEndpoint(originalOrigin: String, originalSession: WireUuid, delivery: TransferDelivery,
        role: TransferEndpointRole, originalSourcePermit: TransferQuiescePermit?, originalDestinationPermit: TransferDestinationPermit?,
        sourceClosure: RetiredExecutorQuiescence?, capturedBody: String): CompanionHttpResult<RetiredTransferFacts> =
        retireTransferEndpoint(originalOrigin, originalSession, delivery, role, originalSourcePermit, originalDestinationPermit,
            sourceClosure, capturedBody, metadataAuthorizationJson = null)
    /** Runtime's metadata-only original request and factual execution never become an executable permit. */
    suspend fun retireTransferEndpointMetadata(originalOrigin: String, originalSession: WireUuid, delivery: TransferDelivery,
        role: TransferEndpointRole, originalAuthorizationJson: String, sourceClosure: RetiredExecutorQuiescence?,
        capturedBody: String): CompanionHttpResult<RetiredTransferFacts> =
        retireTransferEndpoint(originalOrigin, originalSession, delivery, role, null, null, sourceClosure, capturedBody, originalAuthorizationJson)
    private suspend fun retireTransferEndpoint(originalOrigin: String, originalSession: WireUuid, delivery: TransferDelivery,
        role: TransferEndpointRole, originalSourcePermit: TransferQuiescePermit?, originalDestinationPermit: TransferDestinationPermit?,
        sourceClosure: RetiredExecutorQuiescence?, capturedBody: String, metadataAuthorizationJson: String?): CompanionHttpResult<RetiredTransferFacts> {
        if (originalOrigin.trimEnd('/') != authority.serverOrigin.trimEnd('/') || authority.serverAuthSessionId == null || originalSession.value == authority.serverAuthSessionId)
            return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        val packet = runCatching { connectedJson.decodeFromString<RetireTransferEndpoint>(capturedBody) }.getOrNull()
        val destination = role == TransferEndpointRole.Destination
        val valid = runCatching {
            require(role != TransferEndpointRole.Controller && packet != null && packet.version == 1 && capturedBody.toByteArray(Charsets.UTF_8).size <= 65_536 &&
                packet.originalAuthSessionId == originalSession && boundaryIdentityValid(packet.requestId, packet.issuedAt))
            delivery.request.validate(); delivery.receipt.validateFor(delivery.request)
            val expectedExecution = if (destination) delivery.receipt.destinationExecutionId else delivery.receipt.sourceExecutionId
            val expected = if (metadataAuthorizationJson != null) {
                require(expectedExecution != null && delivery.receipt.observed == null && metadataAuthorizationJson.toByteArray(Charsets.UTF_8).size in 1..65_536)
                val endpoint = if (destination) delivery.request.destination else delivery.request.source
                delivery.validateFor(endpoint.expected.fence, destination)
                if (destination) {
                    val original = connectedJson.decodeFromString<PrepareTransferDestination>(metadataAuthorizationJson)
                    original.runtime.validate()
                    require(boundaryIdentityValid(original.requestId, original.issuedAt) && delivery.receipt.ownershipCommitted &&
                        original.runtime.context == null && original.runtime.state == RuntimeState.Idle && original.runtime.position == null &&
                        original.runtime.fence.incarnation == endpoint.expected.fence.incarnation &&
                        original.runtime.fence.controlEpoch == endpoint.expected.fence.controlEpoch &&
                        original.runtime.fence.localGeneration > endpoint.expected.fence.localGeneration && original.runtime.advancesExpectedCursor(endpoint.expected.snapshotSequence) &&
                        ActionKind.Transfer in original.runtime.capabilities.actions)
                    original.runtime.fence
                } else {
                    val original = connectedJson.decodeFromString<AuthorizeTransferSource>(metadataAuthorizationJson)
                    original.snapshot.validate()
                    require(boundaryIdentityValid(original.requestId, original.issuedAt) && !delivery.receipt.ownershipCommitted &&
                        delivery.receipt.state in setOf(TransferState.SourcePauseAuthorized, TransferState.SourcePauseUnknown,
                            TransferState.Cancelled, TransferState.Superseded, TransferState.Expired) &&
                        original.snapshot.fence == endpoint.expected.fence && transferContextCompatible(endpoint.expected.context, original.snapshot.context) &&
                        original.snapshot.reachesExpectedCursor(endpoint.expected.snapshotSequence) && original.snapshot.state in setOf(RuntimeState.Playing, RuntimeState.Paused) &&
                        ActionKind.Transfer in original.snapshot.capabilities.actions)
                    original.snapshot.fence
                }
            } else if (destination) {
                originalDestinationPermit?.let { require(it.operationId == delivery.request.operationId && it.destinationOperationId == delivery.receipt.destinationOperationId && it.executionId == expectedExecution) }
                originalDestinationPermit?.expected?.fence ?: delivery.request.destination.expected.fence
            } else {
                originalSourcePermit?.let { require(it.operationId == delivery.request.operationId && it.executionId == expectedExecution) }
                originalSourcePermit?.expected?.fence ?: delivery.request.source.expected.fence
            }
            require(packet.executionId == expectedExecution && packet.expected == expected)
            if (expectedExecution != null && metadataAuthorizationJson == null)
                require(if (destination) originalDestinationPermit != null else originalSourcePermit != null)
            packet.expected.validate()
            require(java.util.UUID.fromString(packet.quiescence.witnessId.value).version() == 7 &&
                packet.quiescence.dispatchBarrier >= 0 && packet.quiescence.drainedThrough == packet.quiescence.dispatchBarrier)
            if (destination && sourceClosure != null) require(packet.quiescence.witnessId != sourceClosure.witnessId &&
                packet.quiescence.executorInstanceId != sourceClosure.executorInstanceId)
            if (destination && !delivery.receipt.ownershipCommitted && delivery.receipt.sourceExecutionId != null &&
                delivery.receipt.sourceFailedBeforeEffect == null && delivery.receipt.state != TransferState.SourcePausedObserved)
                error("Destination closure cannot release an unresolved source pause")
        }.isSuccess
        if (!valid || packet == null) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return post("$CONNECTED/transfers/${delivery.request.operationId.value}/retire", capturedBody) {
            runCatching {
                it.validateFor(delivery.request)
                require(it.originalAuthSessionId == originalSession && it.endpoint == role && it.receipt.destinationOperationId == delivery.receipt.destinationOperationId &&
                    (if (destination) it.receipt.destinationExecutionId else it.receipt.sourceExecutionId) == packet.executionId &&
                    (if (destination) it.destinationRetirementWitnessId else it.sourceRetirementWitnessId) == packet.quiescence.witnessId)
            }.isSuccess
        }
    }
    private fun ownBoundary(receiver: ReceiverKey): Boolean = authority.serverAuthSessionId != null &&
        authority.controllerClientDeviceId != null && receiver.deviceSessionId == authority.controllerDeviceSessionId &&
        runCatching { WireUuid(receiver.deviceSessionId); WireUuid(receiver.incarnation) }.isSuccess
    private fun currentBoundary(original: RecoveredCompanionBoundary): Boolean = binding.current() &&
        original.authority.recoveryScope == authority.recoveryScope && original.originalAuthSessionId.value == authority.serverAuthSessionId &&
        original.originalClientDeviceId.value == authority.controllerClientDeviceId && ownBoundary(original.receiver)

    /** Authorized retained channel identity only; None is no pointer, never a guessed target or load. */
    suspend fun queueReturnTarget(grant: ConnectedGrant, originOperationId: WireUuid? = null): CompanionHttpResult<QueueReturnTargetFacts?> {
        val query = originOperationId?.let { "?origin_operation_id=${it.value}" } ?: ""
        return get("$CONNECTED/grants/${grant.grantId.value}/queue/return-target$query") { facts ->
            facts == null || facts.version == 1 && facts.queueRevision >= 0 && facts.target !is StartTarget.OrdinaryMedia &&
                if (originOperationId == null) facts.retiredQueue == null else facts.retiredQueue?.let {
                    it.originOperationId == originOperationId && it.expectedQueueRevision > 0
                } == true
        }
    }
    /** Actual receiver's queue, never a selected phone-control grant or a sibling receiver. */
    suspend fun ownQueue(receiver: ReceiverKey): CompanionHttpResult<QueueSnapshot> {
        if (!ownBoundary(receiver)) return failure(CompanionHttpFailure.MissingIdentity, CompanionDelivery.ReadOnly)
        return get("$CONNECTED/receivers/${receiver.incarnation}/queue") { q ->
            q.version == 1 && q.revision >= 0 && q.entries.size <= 64 && q.entries.map { it.entryId }.distinct().size == q.entries.size &&
                q.unavailableEntryIds.distinct().size == q.unavailableEntryIds.size && q.unavailableEntryIds.all { id -> q.entries.any { it.entryId == id } } &&
                q.entries.all { it.target is StartTarget.OrdinaryMedia && it.target.mediaId.playable }
        }
    }
    /** Live once-capture with actual closure. Legacy/cold records remain facts-only. */
    suspend fun prepareQueueBoundary(receiver: ReceiverKey, original: SubmitQueueBoundary): CompanionHttpResult<PreparedQueueBoundary> = withContext(io) {
        if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        if (!ownBoundary(receiver)) return@withContext failure(CompanionHttpFailure.MissingIdentity, CompanionDelivery.NotDispatched)
        if (!original.validForDispatch() || original.expected.fence.incarnation.value != receiver.incarnation)
            return@withContext failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        try {
            val body = connectedJson.encodeToString(original); require(body.toByteArray().size <= 65_536)
            journal.prepareBoundary(authority, receiver, original, body)
            if (!binding.current()) failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
            else CompanionHttpResult.Success(PreparedQueueBoundary.captured(authority, receiver, original, body))
        } catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.NotDispatched) }
    }
    /** One first original POST only. Replay/facts cannot delegate the normal SDK or allocate/load. */
    suspend fun submitQueueBoundary(prepared: PreparedQueueBoundary): CompanionHttpResult<QueueBoundaryDecisionResult> {
        if (!binding.current() || prepared.authority != authority || !ownBoundary(prepared.receiver))
            return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        if (!boundaryAllowed()) return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        if (!prepared.consumed.compareAndSet(false, true)) return failure(CompanionHttpFailure.AlreadyConsumed, CompanionDelivery.NotDispatched)
        try {
            withContext(io) { journal.boundaryTransition(authority, prepared.original.operationId, CompanionJournalPhase.DispatchIntent) }
            val result = post<QueueBoundaryReply>("$CONNECTED/receivers/${prepared.receiver.incarnation}/queue/eof", prepared.body) { reply ->
                runCatching {
                    reply.factualReceipt().validateFor(prepared.original)
                    when (reply) {
                        is QueueBoundaryReply.AdvanceNormally -> require(reply.receipt.choice == QueueBoundaryChoice.AdvanceNormally &&
                            reply.receipt.state == QueueBoundaryState.NormalAdvanceSelected && !reply.receipt.eofAccepted && reply.receipt.executionId == null && reply.receipt.observed == null)
                        is QueueBoundaryReply.AwaitRuntime -> require(reply.receipt.choice != QueueBoundaryChoice.AdvanceNormally &&
                            reply.receipt.state == QueueBoundaryState.Selected && reply.receipt.eofAccepted && reply.receipt.executionId == null && reply.receipt.observed == null)
                        is QueueBoundaryReply.Facts -> Unit
                        is QueueBoundaryReply.Prepare -> error("Load permit requires the captured empty runtime preparation")
                    }
                }.isSuccess
            }
            val reply = (result as? CompanionHttpResult.Success)?.value
            val admitted = withContext(io) { journal.boundaryTransition(authority, prepared.original.operationId, CompanionJournalPhase.Uncertain, reply?.factualReceipt()) }
            if (result is CompanionHttpResult.Failure) return result
            if (!binding.current()) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.Uncertain)
            val receipt = requireNotNull(admitted)
            if (reply?.factualReceipt() != receipt) return CompanionHttpResult.Success(QueueBoundaryDecisionResult.Facts(receipt))
            return CompanionHttpResult.Success(when (reply) {
                is QueueBoundaryReply.AdvanceNormally -> QueueBoundaryDecisionResult.AdvanceNormally(receipt,
                    FreshQueueBoundaryDecision.captured(authority, prepared.receiver, prepared.original, prepared.body, receipt, QueueBoundaryDecisionPurpose.NormalOwner, binding::current))
                is QueueBoundaryReply.AwaitRuntime -> QueueBoundaryDecisionResult.AwaitRuntime(receipt,
                    FreshQueueBoundaryDecision.captured(authority, prepared.receiver, prepared.original, prepared.body, receipt, QueueBoundaryDecisionPurpose.AllocateRuntime, binding::current))
                else -> QueueBoundaryDecisionResult.Facts(receipt)
            })
        } catch (cancelled: CancellationException) {
            withContext(NonCancellable + io) { runCatching { journal.boundaryTransition(authority, prepared.original.operationId, CompanionJournalPhase.Uncertain) } }
            throw cancelled
        } catch (_: Exception) { return failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.Uncertain) }
    }
    /** Actual allocation + once-captured bytes from Runtime. A factual EOF acknowledgement is insufficient. */
    suspend fun prepareQueueBoundaryRuntime(decision: FreshQueueBoundaryDecision, capturedBody: String): CompanionHttpResult<QueueBoundaryPreparationResult> {
        if (!binding.current() || decision.authority != authority || !decision.current() || !ownBoundary(decision.receiver))
            return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        if (!boundaryAllowed()) return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        val packet = runCatching { connectedJson.decodeFromString<PrepareQueueBoundary>(capturedBody) }.getOrNull()
        if (packet == null || capturedBody.toByteArray().size > 65_536 || !packet.validFor(decision.original))
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        if (!decision.claimPreparation()) return failure(CompanionHttpFailure.AlreadyConsumed, CompanionDelivery.NotDispatched)
        try {
            withContext(io) { journal.prepareBoundaryRuntime(authority, decision.original.operationId, capturedBody, packet) }
            val result = post<QueueBoundaryReply>("$CONNECTED/queue-boundaries/${decision.original.operationId.value}/prepare", capturedBody) { reply ->
                runCatching {
                    reply.validateFor(decision.original)
                    when (reply) {
                        is QueueBoundaryReply.Prepare -> {
                            require(reply.receipt.state == QueueBoundaryState.LoadAuthorized && reply.receipt.eofAccepted && reply.receipt.observed == null &&
                                reply.permit.expected == packet.runtime.expected() && Instant.parse(reply.permit.expiresAt) <= Instant.parse(decision.original.expiresAt))
                            val context = reply.permit.prepared.boundaryContext()
                            require(context.contextKind() in packet.runtime.capabilities.contexts)
                            when (val choice = reply.receipt.choice) {
                                is QueueBoundaryChoice.StartEntry -> require((reply.permit.prepared as? PreparedPlayback.Ordinary)?.validFor(choice.entry.target as StartTarget.OrdinaryMedia, authority.controllerClientDeviceId) == true)
                                is QueueBoundaryChoice.ResumeContinuation -> require(context.contextKind() == choice.context)
                                QueueBoundaryChoice.AdvanceNormally -> error("Normal delegation cannot become a queued load")
                            }
                        }
                        is QueueBoundaryReply.Facts -> Unit
                        else -> error("Only first Prepare or Facts is a preparation response")
                    }
                }.isSuccess
            }
            val reply = (result as? CompanionHttpResult.Success)?.value
            val receipt = withContext(io) { journal.boundaryTransition(authority, decision.original.operationId, CompanionJournalPhase.Uncertain, reply?.factualReceipt()) }
            if (result is CompanionHttpResult.Failure) return result
            if (!binding.current()) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.Uncertain)
            val admitted = requireNotNull(receipt)
            return CompanionHttpResult.Success(if (reply is QueueBoundaryReply.Prepare && admitted == reply.receipt)
                QueueBoundaryPreparationResult.Prepared(admitted, FreshQueueBoundaryAuthorization.captured(authority, decision.receiver, decision.original,
                    decision.originalJson, capturedBody, reply.permit, connectedJson.encodeToString(reply.permit), admitted, binding::current))
            else QueueBoundaryPreparationResult.Facts(admitted))
        } catch (cancelled: CancellationException) {
            withContext(NonCancellable + io) { runCatching { journal.boundaryTransition(authority, decision.original.operationId, CompanionJournalPhase.Uncertain) } }
            throw cancelled
        } catch (_: CompanionJournalConflict) { return failure(CompanionHttpFailure.InvalidResponse, CompanionDelivery.Uncertain) }
        catch (_: Exception) { return failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.Uncertain) }
    }
    /** GET strips authority by construction. It returns/persists only the original source receipt. */
    suspend fun queueBoundaryFacts(original: RecoveredCompanionBoundary): CompanionHttpResult<QueueBoundaryReceipt> {
        if (!currentBoundary(original)) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
        val result = get<QueueBoundaryReceipt>("$CONNECTED/queue-boundaries/${original.operationId.value}") { runCatching { it.validateFor(original.original) }.isSuccess }
        if (result is CompanionHttpResult.Failure) return result
        return try {
            val admitted = withContext(io) { journal.boundaryTransition(authority, original.operationId, CompanionJournalPhase.Uncertain, (result as CompanionHttpResult.Success).value) }
            if (!currentBoundary(original)) failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
            else CompanionHttpResult.Success(requireNotNull(admitted))
        } catch (_: CompanionJournalConflict) { failure(CompanionHttpFailure.InvalidResponse, CompanionDelivery.ReadOnly) }
        catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.ReadOnly) }
    }
    private fun matchesBoundaryPermit(original: RecoveredCompanionBoundary, permit: QueueBoundaryPermit): Boolean =
        original.preparation?.runtime?.expected() == permit.expected && permit.operationId == original.operationId &&
            original.lastReceipt?.executionId == permit.executionId

    /** The positive no-dispatch or Unknown packet was captured by Runtime in its sole journal. */
    suspend fun reportQueueBoundaryFailure(original: RecoveredCompanionBoundary, permit: QueueBoundaryPermit,
                                          capturedBody: String): CompanionHttpResult<QueueBoundaryReceipt> {
        if (!currentBoundary(original)) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        val packet = runCatching { connectedJson.decodeFromString<ReportFailure>(capturedBody) }.getOrNull()
        if (packet == null || capturedBody.toByteArray(Charsets.UTF_8).size > 65_536 ||
            !matchesBoundaryPermit(original, permit) || packet.executionId != permit.executionId)
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        val result = post<QueueBoundaryReceipt>("$CONNECTED/queue-boundaries/${original.operationId.value}/failed", capturedBody) {
            runCatching {
                it.validateFor(original.original)
                require(it.eofAccepted && it.executionId == permit.executionId && it.observed == null)
                if (packet.kind == FailureKind.BeforeEffect) require(it.state == QueueBoundaryState.LoadFailedBeforeEffect &&
                    it.targetFailedBeforeEffect == ReplacementTargetBeforeEffect(permit.executionId, permit.expected.fence))
                else require(it.state == QueueBoundaryState.LoadUnknown && it.targetFailedBeforeEffect == null)
            }.isSuccess
        }
        if (result is CompanionHttpResult.Failure) return result
        return try {
            val admitted = withContext(io) { journal.boundaryTransition(authority, original.operationId, CompanionJournalPhase.Uncertain,
                (result as CompanionHttpResult.Success).value) }
            if (!currentBoundary(original)) failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.Uncertain)
            else CompanionHttpResult.Success(requireNotNull(admitted))
        } catch (_: CompanionJournalConflict) { failure(CompanionHttpFailure.InvalidResponse, CompanionDelivery.Uncertain) }
        catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.Uncertain) }
    }
    private fun retiredBoundaryScope(original: RecoveredCompanionBoundary): Boolean = binding.current() &&
        original.authority.recoveryScope == authority.recoveryScope && authority.serverAuthSessionId != null &&
        original.originalAuthSessionId.value != authority.serverAuthSessionId &&
        original.receiver.deviceSessionId == authority.controllerDeviceSessionId &&
        original.originalClientDeviceId.value == authority.controllerClientDeviceId

    /** Strict Full-family historical GET; no queue migration, renewed permit or native action. */
    suspend fun retiredQueueBoundaryFacts(original: RecoveredCompanionBoundary): CompanionHttpResult<RetiredQueueBoundaryFacts> {
        if (!retiredBoundaryScope(original)) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
        val result = get<RetiredQueueBoundaryFacts>("$CONNECTED/queue-boundaries/${original.operationId.value}/retired?original_auth_session_id=${original.originalAuthSessionId.value}") {
            runCatching { it.validateFor(original.original); require(it.originalAuthSessionId == original.originalAuthSessionId) }.isSuccess
        }
        return admitRetiredBoundary(original, result, CompanionDelivery.ReadOnly)
    }
    /** Exact persisted positive closure. After target allocation the old source closure is insufficient. */
    suspend fun retireQueueBoundary(original: RecoveredCompanionBoundary, permit: QueueBoundaryPermit?,
                                    capturedBody: String): CompanionHttpResult<RetiredQueueBoundaryFacts> =
        retireQueueBoundary(original, permit, capturedBody, metadataOnly = false)
    /** Lost first response or never-accepted load: factual ID + original allocation, never a reconstructed permit. */
    suspend fun retireQueueBoundaryMetadata(original: RecoveredCompanionBoundary,
        capturedBody: String): CompanionHttpResult<RetiredQueueBoundaryFacts> =
        retireQueueBoundary(original, null, capturedBody, metadataOnly = true)
    private suspend fun retireQueueBoundary(original: RecoveredCompanionBoundary, permit: QueueBoundaryPermit?,
        capturedBody: String, metadataOnly: Boolean): CompanionHttpResult<RetiredQueueBoundaryFacts> {
        if (!retiredBoundaryScope(original)) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        val request = runCatching { connectedJson.decodeFromString<RetireQueueBoundary>(capturedBody) }.getOrNull()
        val valid = runCatching {
            require(request != null && capturedBody.toByteArray(Charsets.UTF_8).size <= 65_536 && request.version == 1 &&
                request.originalAuthSessionId == original.originalAuthSessionId && boundaryIdentityValid(request.requestId, request.issuedAt))
            val expected = original.preparation?.runtime?.fence ?: original.original.snapshot.fence
            request.expected.validate()
            require(request.expected == expected && request.executionId == original.lastReceipt?.executionId)
            if (metadataOnly) {
                val facts = requireNotNull(original.lastReceipt)
                facts.validateFor(original.original)
                require(facts.eofAccepted && facts.executionId != null && original.preparation != null &&
                    facts.observed == null && facts.state in setOf(QueueBoundaryState.LoadAuthorized, QueueBoundaryState.LoadUnknown,
                        QueueBoundaryState.LoadFailedBeforeEffect, QueueBoundaryState.Superseded))
            }
            if (request.executionId != null) {
                if (!metadataOnly) require(permit != null && matchesBoundaryPermit(original, permit) && permit.executionId == request.executionId)
                val source = requireNotNull(original.original.closedExecutor)
                require(request.quiescence.witnessId != source.witnessId && request.quiescence.executorInstanceId != source.executorInstanceId)
            } else require(permit == null && original.lastReceipt != null)
            require(java.util.UUID.fromString(request.quiescence.witnessId.value).version() == 7 &&
                request.quiescence.dispatchBarrier >= 0 && request.quiescence.drainedThrough == request.quiescence.dispatchBarrier)
        }.isSuccess
        if (!valid || request == null) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        val result = post<RetiredQueueBoundaryFacts>("$CONNECTED/queue-boundaries/${original.operationId.value}/retire", capturedBody) {
            runCatching {
                it.validateFor(original.original)
                require(it.originalAuthSessionId == original.originalAuthSessionId && it.retirementRequestId == request.requestId &&
                    it.witnessId == request.quiescence.witnessId && it.lastReceipt.executionId == request.executionId)
            }.isSuccess
        }
        return admitRetiredBoundary(original, result, CompanionDelivery.Uncertain)
    }
    private suspend fun admitRetiredBoundary(original: RecoveredCompanionBoundary,
        result: CompanionHttpResult<RetiredQueueBoundaryFacts>, delivery: CompanionDelivery): CompanionHttpResult<RetiredQueueBoundaryFacts> {
        if (result is CompanionHttpResult.Failure) return result
        return try {
            val admitted = withContext(io) { journal.retireBoundary(authority, original, (result as CompanionHttpResult.Success).value) }
            if (!retiredBoundaryScope(original)) failure(CompanionHttpFailure.BindingChanged, delivery) else CompanionHttpResult.Success(admitted)
        } catch (_: CompanionJournalConflict) { failure(CompanionHttpFailure.InvalidResponse, delivery) }
        catch (_: IllegalArgumentException) { failure(CompanionHttpFailure.InvalidResponse, delivery) }
        catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, delivery) }
    }
    /** Runtime's persisted actual Started packet, unchanged. No requested resume value becomes observation. */
    suspend fun observeQueueBoundary(original: RecoveredCompanionBoundary, permit: QueueBoundaryPermit, capturedBody: String): CompanionHttpResult<QueueBoundaryReceipt> {
        if (!currentBoundary(original)) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        val packet = runCatching { connectedJson.decodeFromString<ObservedCommand>(capturedBody) }.getOrNull()
        val preparedRuntime = original.preparation?.runtime
        val context = permit.prepared.boundaryContext()
        val valid = runCatching {
            require(packet != null && capturedBody.toByteArray().size <= 65_536 && preparedRuntime != null && permit.expected == preparedRuntime.expected() &&
                permit.operationId == original.operationId && packet.executionId == permit.executionId)
            packet.snapshot.validate(); context.validate()
            val started = packet.effect as? ObservedEffect.Started ?: error("Actual Started required")
            require(packet.snapshot.fence == permit.expected.fence && packet.snapshot.advancesExpectedCursor(permit.expected.snapshotSequence) &&
                packet.snapshot.context == context && started.context == context && started.firstPosition == packet.snapshot.position &&
                packet.snapshot.state in setOf(RuntimeState.Playing, RuntimeState.Paused))
            if (context !is PlaybackContext.Ordinary) require(packet.progress == null)
        }.isSuccess
        if (!valid || packet == null) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        val result = post<QueueBoundaryReceipt>("$CONNECTED/queue-boundaries/${original.operationId.value}/observed", capturedBody) {
            runCatching { it.validateFor(original.original) }.isSuccess && it.state == QueueBoundaryState.Started && it.eofAccepted &&
                it.executionId == permit.executionId && it.observed == packet.effect
        }
        if (result is CompanionHttpResult.Failure) return result
        return try {
            val admitted = withContext(io) { journal.boundaryTransition(authority, original.operationId, CompanionJournalPhase.Uncertain, (result as CompanionHttpResult.Success).value) }
            if (!currentBoundary(original)) failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.Uncertain)
            else CompanionHttpResult.Success(requireNotNull(admitted))
        } catch (_: CompanionJournalConflict) { failure(CompanionHttpFailure.InvalidResponse, CompanionDelivery.Uncertain) }
        catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.Uncertain) }
    }

    /** Factual local capture retained for legacy declaration-only records; it creates no POST token. */
    suspend fun captureQueueBoundary(receiver: ReceiverKey, original: SubmitQueueBoundary): CompanionHttpResult<RecoveredCompanionBoundary> = withContext(io) {
        if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        if (authority.serverAuthSessionId == null || authority.controllerDeviceSessionId == null || authority.controllerClientDeviceId == null)
            return@withContext failure(CompanionHttpFailure.MissingIdentity, CompanionDelivery.NotDispatched)
        try {
            val body = connectedJson.encodeToString(original)
            journal.prepareBoundary(authority, receiver, original, body)
            val fact = journal.recoverBoundaries(authority).single { it.operationId == original.operationId }
            if (!binding.current()) failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched) else CompanionHttpResult.Success(fact)
        } catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.NotDispatched) }
    }
    suspend fun recoverQueueBoundaries(): CompanionHttpResult<List<RecoveredCompanionBoundary>> = withContext(io) {
        if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
        try {
            val facts = journal.recoverBoundaries(authority)
            if (!binding.current()) failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly) else CompanionHttpResult.Success(facts)
        } catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.ReadOnly) }
    }
    /** ALL input paths here are factual: retain receipt only, discard any directive, return its object. */
    suspend fun admitQueueBoundaryFacts(original: RecoveredCompanionBoundary, reply: QueueBoundaryReply): CompanionHttpResult<JsonObject> = withContext(io) {
        if (!binding.current() || original.authority.recoveryScope != authority.recoveryScope ||
            original.originalAuthSessionId.value != authority.serverAuthSessionId || original.receiver.deviceSessionId != authority.controllerDeviceSessionId ||
            original.originalClientDeviceId.value != authority.controllerClientDeviceId)
            return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
        try {
            reply.validateFor(original.original)
            val receipt = reply.factsOnly().receipt
            val admitted = journal.boundaryTransition(authority, original.operationId, CompanionJournalPhase.Uncertain, receipt) ?: error("Boundary fact missing")
            if (!binding.current()) failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly) else CompanionHttpResult.Success(admitted.receiptObject())
        } catch (_: CompanionJournalConflict) { failure(CompanionHttpFailure.InvalidResponse, CompanionDelivery.ReadOnly) }
        catch (_: IllegalArgumentException) { failure(CompanionHttpFailure.InvalidResponse, CompanionDelivery.ReadOnly) }
        catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.ReadOnly) }
    }

    /** Own-session factual counters only; never an executable incarnation restore or Play. */
    suspend fun enrollment(incarnation: WireUuid, timeoutMillis: Long = 5_000): CompanionHttpResult<ReceiverEnrollment> =
        getBounded("$CONNECTED/receivers/${incarnation.value}/enrollment", timeoutMillis) {
            it.version == 1 && ownReceiver(it.receiver) && it.receiver.incarnation == incarnation && it.controlEpoch >= 0 && it.localSequence >= 0 &&
                (it.snapshotSequence == null || it.snapshotSequence > 0)
        }

    /** Distinct retired-authority facts route. Matching a local logical login does not authorize it. */
    suspend fun retiredFacts(recovered: RecoveredCompanionCommand): CompanionHttpResult<RetiredCommandFacts> {
        if (recovered.authority.recoveryScope != authority.recoveryScope) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        val original = recovered.originalAuthSessionId ?: return failure(CompanionHttpFailure.MissingIdentity, CompanionDelivery.ReadOnly)
        val current = authority.serverAuthSessionId ?: return failure(CompanionHttpFailure.MissingIdentity, CompanionDelivery.ReadOnly)
        if (current == original.value) return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.ReadOnly)
        val result = get<RetiredCommandFacts>("$CONNECTED/commands/${recovered.operationId.value}/recovery?original_auth_session_id=${original.value}") {
            runCatching {
                it.validate()
                it.originalAuthSessionId == original && it.endpoint == RecoveredEndpoint.Controller && matches(recovered.original, it.lastReceipt)
            }.getOrDefault(false)
        }
        if (result is CompanionHttpResult.Success) {
            val admitted = try {
                withContext(io) { journal.retire(authority, recovered.operationId, result.value) }
            } catch (_: CompanionJournalConflict) { return failure(CompanionHttpFailure.InvalidResponse, CompanionDelivery.ReadOnly) }
            catch (_: Exception) { return failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.ReadOnly) }
            if (!binding.current()) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
            return CompanionHttpResult.Success(admitted)
        }
        // Denied/missing lineage and record remain effect-unknown. No ordinary receipt fallback or POST.
        return result
    }

    /** Serialize once and durably record before any effect dispatch; no network or implicit target selection. */
    suspend fun prepare(request: SubmitCommand, receiver: ReceiverKey? = null): CompanionHttpResult<PreparedConnectedCommand> = withContext(io) {
        if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        if (authority.serverAuthSessionId == null || authority.controllerDeviceSessionId == null || authority.controllerClientDeviceId == null)
            return@withContext failure(CompanionHttpFailure.MissingIdentity, CompanionDelivery.NotDispatched)
        try {
            listOf(authority.serverAuthSessionId, authority.controllerDeviceSessionId, authority.controllerClientDeviceId).forEach { WireUuid(requireNotNull(it)) }
            validateRequest(request)
            val body = connectedJson.encodeToString(request)
            require(body.toByteArray().size <= 65_536)
            journal.prepare(binding.authority, body, request, receiver = receiver)
            if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
            CompanionHttpResult.Success(PreparedConnectedCommand.create(binding.authority, request, body))
        } catch (_: DateTimeException) { failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched) }
        catch (_: IOException) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.NotDispatched) }
        catch (_: IllegalStateException) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.NotDispatched) }
        catch (_: IllegalArgumentException) { failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched) }
    }

    /** Current service advertises command_lifecycle=false/actions=[]; this refuses before HTTP. */
    suspend fun prepareChannelRecovery(intent: SubmitChannelRecovery, origin: CompanionChannelRecoveryOrigin,
        receiver: ReceiverKey): CompanionHttpResult<PreparedChannelRecovery> = withContext(io) {
        if (!binding.current() || origin.scope != authority.recoveryScope) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        if (!intent.validFor(origin) || receiver.deviceSessionId != origin.receiverDeviceSessionId.value ||
            receiver.incarnation != intent.command.expected.fence.incarnation.value || authority.serverAuthSessionId == null ||
            authority.controllerDeviceSessionId == null || authority.controllerClientDeviceId == null)
            return@withContext failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        if (capabilities?.commandLifecycle != true || intent.command.action.channelStartContext() !in (capabilities?.contexts ?: emptyList()) ||
            ActionKind.PlaySelected !in (capabilities?.actions ?: emptyList())) return@withContext failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        try {
            validateRequest(intent.command)
            require(boundaryIdentityValid(intent.command.operationId, intent.command.issuedAt))
            val bytes = connectedJson.encodeToString(intent); require(bytes.toByteArray(Charsets.UTF_8).size <= 65_536)
            journal.prepareChannelRecovery(authority, intent, bytes, receiver)
            if (!binding.current()) failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
            else CompanionHttpResult.Success(PreparedChannelRecovery.captured(authority, intent, bytes))
        } catch (_: IOException) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.NotDispatched) }
        catch (_: IllegalStateException) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.NotDispatched) }
        catch (_: IllegalArgumentException) { failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched) }
    }
    suspend fun submitChannelRecovery(prepared: PreparedChannelRecovery): CompanionHttpResult<CommandReceipt> {
        if (!binding.current() || prepared.authority != authority) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        if (capabilities?.commandLifecycle != true || ActionKind.PlaySelected !in (capabilities?.actions ?: emptyList()))
            return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        val path = "$CONNECTED/channel-recoveries"
        return submitPreparedCommand(prepared.authority, prepared.original.command, prepared.body, prepared.consumed, path)
    }
    /** Actual bracketed displayed queue is factual input; server alone owns the opaque return locator. */
    suspend fun prepareQueueReturnResume(intent: SubmitQueueReturnResume, receiver: ReceiverKey,
        queue: QueueSnapshot): CompanionHttpResult<PreparedQueueReturnResume> = prepareQueuePlaybackResume(intent, receiver, queue, false)
    suspend fun prepareQueuePlaybackResume(intent: SubmitQueueReturnResume, receiver: ReceiverKey,
        queue: QueueSnapshot): CompanionHttpResult<PreparedQueueReturnResume> = prepareQueuePlaybackResume(intent, receiver, queue, true)
    /** Explicit retired carry only; source CAS and exact retained-target identity remain server admission. */
    suspend fun prepareRetiredQueuePlaybackResume(intent: SubmitQueueReturnResume, origin: CompanionRetiredWaitingOrigin,
        receiver: ReceiverKey, destinationQueue: QueueSnapshot): CompanionHttpResult<PreparedQueueReturnResume> =
        prepareQueuePlaybackResume(intent, receiver, destinationQueue, true, origin)
    private suspend fun prepareQueuePlaybackResume(intent: SubmitQueueReturnResume, receiver: ReceiverKey,
        queue: QueueSnapshot, allowHead: Boolean, retired: CompanionRetiredWaitingOrigin? = null): CompanionHttpResult<PreparedQueueReturnResume> = withContext(io) {
        if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        val valid = runCatching {
            validateRequest(intent.command); queue.validate(64)
            require(intent.command.expected.context == null &&
                !queue.boundaryPending && queue.revision > 0 && intent.expectedQueueRevision == queue.revision &&
                boundaryIdentityValid(intent.command.operationId, intent.command.issuedAt) && receiver.incarnation == intent.command.expected.fence.incarnation.value &&
                authority.serverAuthSessionId != null && authority.controllerDeviceSessionId != null && authority.controllerClientDeviceId != null)
            if (retired == null) require(intent.retiredQueue == null) else {
                retired.queue.validate(64)
                require(retired.scope == authority.recoveryScope && retired.receiver.deviceSessionId == receiver.deviceSessionId &&
                    retired.receiver.incarnation != receiver.incarnation && intent.retiredQueue == retired.locator() &&
                    queue.entries.isEmpty() && queue.continuation == null && !retired.queue.boundaryPending)
            }
            val source = retired?.queue ?: queue
            if (source.entries.isNotEmpty()) {
                val action = intent.command.action as? Action.PlaySelected ?: error("Selected target required")
                require(allowHead && action.placement == com.ferrex.android.core.companion.wire.Placement.Now && action.target == source.entries.first().target &&
                    source.entries.first().entryId !in source.unavailableEntryIds)
            } else require(intent.command.action.channelStartContext() == source.continuation && source.continuation != null)
        }.isSuccess
        if (!valid) return@withContext failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        if (capabilities?.commandLifecycle != true || capabilities?.queue != true || ActionKind.PlaySelected !in (capabilities?.actions ?: emptyList()) ||
            (if ((retired?.queue ?: queue).entries.isEmpty()) (retired?.queue ?: queue).continuation else ContextKind.Ordinary) !in (capabilities?.contexts ?: emptyList())) return@withContext failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        try {
            val bytes = connectedJson.encodeToString(intent); require(bytes.toByteArray(Charsets.UTF_8).size <= 65_536)
            journal.prepareQueueReturnResume(authority, intent, bytes, receiver)
            if (!binding.current()) failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
            else CompanionHttpResult.Success(PreparedQueueReturnResume.captured(authority, intent, bytes, (retired?.queue ?: queue).entries.isNotEmpty()))
        } catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.NotDispatched) }
    }
    suspend fun submitQueueReturnResume(prepared: PreparedQueueReturnResume): CompanionHttpResult<CommandReceipt> {
        if (!binding.current() || prepared.authority != authority) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        if (capabilities?.commandLifecycle != true || capabilities?.queue != true || ActionKind.PlaySelected !in (capabilities?.actions ?: emptyList()))
            return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        val path = "$CONNECTED/" + if (prepared.acceptedHead) "queue-playback-resumes" else "queue-return-resumes"
        return submitPreparedCommand(prepared.authority, prepared.original.command, prepared.body, prepared.consumed, path)
    }
    suspend fun prepareQueuedPlaybackRecovery(intent: SubmitQueuedPlaybackRecovery, origin: CompanionQueuedPlaybackRecoveryOrigin,
        receiver: ReceiverKey, queue: QueueSnapshot): CompanionHttpResult<PreparedQueuedPlaybackRecovery> =
        prepareQueuedPlaybackRecovery(intent, origin, receiver, queue, false)
    suspend fun prepareTransferRecovery(intent: SubmitTransferRecovery, origin: CompanionTransferRecoveryOrigin,
        receiver: ReceiverKey, queue: QueueSnapshot): CompanionHttpResult<PreparedTransferRecovery> = withContext(io) {
        if (!binding.current() || origin.scope != authority.recoveryScope) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        val valid = runCatching {
            validateRequest(intent.command); queue.validate(64)
            val selected = intent.command.action as? Action.PlaySelected ?: error("Selected recovery absent")
            require(selected.placement == com.ferrex.android.core.companion.wire.Placement.Now && selected.target == origin.target.wireTarget() &&
                intent.command.operationId != origin.operationId && intent.originOperationId == origin.operationId && intent.expectedOriginSequence == origin.sequence &&
                intent.expectedOriginSequence > 0 && intent.expectedQueueRevision == queue.revision && queue.revision > 0 && !queue.boundaryPending &&
                intent.command.expected.context == null && receiver.deviceSessionId == origin.receiver.deviceSessionId &&
                receiver.incarnation == intent.command.expected.fence.incarnation.value && boundaryIdentityValid(intent.command.operationId, intent.command.issuedAt))
            if (receiver.incarnation == origin.receiver.incarnation) {
                require(intent.retiredQueueRevision == null)
                val current = intent.command.expected.fence; val failed = origin.targetFailure.expected
                require(current.controlEpoch > failed.controlEpoch || current.controlEpoch == failed.controlEpoch && current.localGeneration > failed.localGeneration)
            } else {
                val old = requireNotNull(origin.retiredQueue); old.validate(64)
                require(intent.retiredQueueRevision == old.revision && old.revision > 0 && !old.boundaryPending && queue.entries.isEmpty() && queue.continuation == null)
            }
        }.isSuccess
        if (!valid) return@withContext failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        if (capabilities?.let { it.commandLifecycle && it.transfer && ActionKind.PlaySelected in it.actions && origin.target.wireTarget().contextKind() in it.contexts } != true)
            return@withContext failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        try {
            val body = connectedJson.encodeToString(intent); require(body.toByteArray(Charsets.UTF_8).size <= 65_536)
            journal.prepareTransferRecovery(authority, intent, body, receiver)
            if (!binding.current()) failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
            else CompanionHttpResult.Success(PreparedTransferRecovery.captured(authority, intent, body))
        } catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.NotDispatched) }
    }
    suspend fun submitTransferRecovery(prepared: PreparedTransferRecovery): CompanionHttpResult<CommandReceipt> {
        if (!binding.current() || prepared.authority != authority) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        val path = "$CONNECTED/transfer-recoveries"
        return submitPreparedCommand(prepared.authority, prepared.original.command, prepared.body, prepared.consumed, path)
    }
    suspend fun preparePlaybackRecovery(intent: SubmitPlaybackRecovery, origin: CompanionPlaybackRecoveryOrigin,
        receiver: ReceiverKey, queue: QueueSnapshot): CompanionHttpResult<PreparedPlaybackRecovery> = withContext(io) {
        if (!binding.current() || origin.scope != authority.recoveryScope) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        val valid = runCatching {
            validateRequest(intent.command); queue.validate(64)
            val selected = intent.command.action as? Action.PlaySelected ?: error("Selected repair absent")
            require(selected.placement == com.ferrex.android.core.companion.wire.Placement.Now && selected.target == origin.target.wireTarget() &&
                intent.command.operationId != origin.operationId && intent.originOperationId == origin.operationId && intent.expectedOriginSequence == origin.sequence &&
                intent.expectedOriginSequence > 0 && intent.expectedQueueRevision == queue.revision && queue.revision > 0 && !queue.boundaryPending &&
                intent.command.expected.context == null && receiver.deviceSessionId == origin.receiver.deviceSessionId &&
                receiver.incarnation == intent.command.expected.fence.incarnation.value && boundaryIdentityValid(intent.command.operationId, intent.command.issuedAt))
            if (receiver.incarnation == origin.receiver.incarnation) {
                require(intent.retiredQueueRevision == null)
                val current = intent.command.expected.fence; val failed = origin.targetFailure.expected
                require(current.controlEpoch > failed.controlEpoch || current.controlEpoch == failed.controlEpoch && current.localGeneration > failed.localGeneration)
            } else {
                val old = requireNotNull(origin.retiredQueue); old.validate(64)
                require(intent.retiredQueueRevision == old.revision && old.revision > 0 && !old.boundaryPending && queue.entries.isEmpty() && queue.continuation == null)
            }
        }.isSuccess
        if (!valid) return@withContext failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        if (capabilities?.let { it.commandLifecycle && ActionKind.PlaySelected in it.actions && origin.target.wireTarget().contextKind() in it.contexts } != true)
            return@withContext failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        try {
            val body = connectedJson.encodeToString(intent); require(body.toByteArray(Charsets.UTF_8).size <= 65_536)
            journal.preparePlaybackRecovery(authority, intent, body, receiver)
            if (!binding.current()) failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
            else CompanionHttpResult.Success(PreparedPlaybackRecovery.captured(authority, intent, body))
        } catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.NotDispatched) }
    }
    suspend fun submitPlaybackRecovery(prepared: PreparedPlaybackRecovery): CompanionHttpResult<CommandReceipt> {
        if (!binding.current() || prepared.authority != authority) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        val path = "$CONNECTED/playback-recoveries"
        return submitPreparedCommand(prepared.authority, prepared.original.command, prepared.body, prepared.consumed, path)
    }
    /** Explicit actual old queue CAS plus empty destination; no merge or implicit scope adoption. */
    suspend fun prepareRetiredQueuedPlaybackRecovery(intent: SubmitQueuedPlaybackRecovery, origin: CompanionQueuedPlaybackRecoveryOrigin,
        receiver: ReceiverKey, queue: QueueSnapshot): CompanionHttpResult<PreparedQueuedPlaybackRecovery> =
        prepareQueuedPlaybackRecovery(intent, origin, receiver, queue, true)
    private suspend fun prepareQueuedPlaybackRecovery(intent: SubmitQueuedPlaybackRecovery, origin: CompanionQueuedPlaybackRecoveryOrigin,
        receiver: ReceiverKey, queue: QueueSnapshot, explicitCarry: Boolean): CompanionHttpResult<PreparedQueuedPlaybackRecovery> = withContext(io) {
        if (!binding.current() || origin.scope != authority.recoveryScope) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        if (receiver.incarnation != origin.receiver.incarnation && !origin.oldQueueKnownEmpty && !explicitCarry)
            return@withContext CompanionHttpResult.Failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched, code = "old_queue_recovery_required")
        val valid = runCatching {
            validateRequest(intent.command); queue.validate(64)
            require(intent.validFor(origin, receiver, explicitCarry) && queue.revision == intent.expectedQueueRevision && !queue.boundaryPending &&
                boundaryIdentityValid(intent.command.operationId, intent.command.issuedAt) && authority.serverAuthSessionId != null &&
                authority.controllerDeviceSessionId != null && authority.controllerClientDeviceId != null)
            if (explicitCarry) {
                val old = requireNotNull(origin.retiredBoundary)
                require(origin.receiver.incarnation != receiver.incarnation && origin.originalReceiverAuthSessionId?.value != authority.serverAuthSessionId &&
                    intent.retiredQueueRevision != null && intent.retiredQueueRevision > 0 && intent.retiredQueueRevision == old.queue.revision &&
                    old.authorityRetired && old.requiresFreshSelection && !old.loadEffectUnknown && old.lastReceipt.observed == null &&
                    old.lastReceipt.targetFailedBeforeEffect == origin.targetFailure && old.lastReceipt.sequence == origin.sequence &&
                    !old.queue.boundaryPending && queue.entries.isEmpty() && queue.continuation == null)
            } else require(intent.retiredQueueRevision == null)
        }.isSuccess
        if (!valid) return@withContext failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        if (!ordinaryStartAllowed() || capabilities?.queue != true) return@withContext failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        try {
            val body = connectedJson.encodeToString(intent); require(body.toByteArray(Charsets.UTF_8).size <= 65_536)
            journal.prepareQueuedPlaybackRecovery(authority, intent, body, receiver)
            if (!binding.current()) failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
            else CompanionHttpResult.Success(PreparedQueuedPlaybackRecovery.captured(authority, intent, body))
        } catch (_: IOException) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.NotDispatched) }
        catch (_: IllegalStateException) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.NotDispatched) }
        catch (_: IllegalArgumentException) { failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched) }
    }
    suspend fun submitQueuedPlaybackRecovery(prepared: PreparedQueuedPlaybackRecovery): CompanionHttpResult<CommandReceipt> {
        if (!binding.current() || prepared.authority != authority) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        if (!ordinaryStartAllowed() || capabilities?.queue != true) return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        val path = "$CONNECTED/queued-playback-recoveries"
        return submitPreparedCommand(prepared.authority, prepared.original.command, prepared.body, prepared.consumed, path)
    }
    suspend fun submit(prepared: PreparedConnectedCommand): CompanionHttpResult<CommandReceipt> {
        if (!binding.current() || prepared.authority != binding.authority) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        val advertised = capabilities
        if (advertised?.commandLifecycle != true || prepared.request.action.actionKind() !in advertised.actions) {
            return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        }
        val reliableController = reliablePlaybackRequested && !httpDowngraded && advertised.reliableTransferVersion == 2
        if (prepared.separate != null && !reliableController) return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        val path = when {
            prepared.separate != null -> "$CONNECTED/separate-starts"
            reliableController -> "$CONNECTED/commands?reliable_transfer_version=2"
            else -> "$CONNECTED/commands"
        }
        return submitPreparedCommand(prepared.authority, prepared.request, prepared.body, prepared.consumed, path)
    }

    /** Shared durable delivery lifecycle for every prepared selected start and repair adapter. */
    private suspend fun submitPreparedCommand(capturedAuthority: CompanionAuthority, original: SubmitCommand,
        body: String, consumed: AtomicBoolean, path: String): CompanionHttpResult<CommandReceipt> {
        if (!binding.current() || capturedAuthority != authority) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        if (!consumed.compareAndSet(false, true)) return failure(CompanionHttpFailure.AlreadyConsumed, CompanionDelivery.NotDispatched)
        try { withContext(io) { journal.transition(authority, original.operationId, CompanionJournalPhase.DispatchIntent) } }
        catch (_: Exception) { return failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.NotDispatched) }
        val result = try {
            post<CommandReceipt>(path, body) { matches(original, it) }
        } catch (cancelled: CancellationException) {
            withContext(NonCancellable + io) { runCatching { journal.transition(authority, original.operationId, CompanionJournalPhase.Uncertain) } }
            throw cancelled
        }
        return record(original.operationId, result)
    }

    /** Cold reconstruction produces facts only. Nothing reads or sends automatically in a constructor. */
    suspend fun recover(): CompanionHttpResult<List<RecoveredCompanionCommand>> = withContext(io) {
        if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        try {
            val records = journal.recover(binding.authority)
            records.forEach { validateRequest(it.original) }
            if (!binding.current()) failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly) else CompanionHttpResult.Success(records)
        } catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.ReadOnly) }
    }
    /** Explicit cold factual lookup of a known operation, including its definite unused outcome. */
    suspend fun recoverRepairHistory(): CompanionHttpResult<List<RecoveredCompanionCommand>> = withContext(io) {
        if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
        try {
            val records = journal.recover(authority, true).filter { it.transferRecoveryIntent != null || it.playbackRecoveryIntent != null }
            if (!binding.current()) failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly) else CompanionHttpResult.Success(records)
        } catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.ReadOnly) }
    }
    suspend fun recoverCommandFacts(id: WireUuid): CompanionHttpResult<RecoveredCompanionCommand?> = withContext(io) {
        if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly)
        try {
            val original = journal.recoverCommandFacts(authority, id)
            if (!binding.current()) failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly) else CompanionHttpResult.Success(original)
        } catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.ReadOnly) }
    }
    suspend fun readback(prepared: PreparedConnectedCommand): CompanionHttpResult<CommandReceipt> = readback(prepared.authority, prepared.request)
    suspend fun readback(recovered: RecoveredCompanionCommand): CompanionHttpResult<CommandReceipt> = readback(recovered.authority, recovered.original,
        recovered.transferRecoveryIntent != null || recovered.playbackRecoveryIntent != null)
    private suspend fun readback(authority: CompanionAuthority, original: SubmitCommand, issuedResume: Boolean = false): CompanionHttpResult<CommandReceipt> {
        if (authority.recoveryScope != binding.authority.recoveryScope) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        if (issuedResume || original.action.channelNextContext(original.expected.context) != null || original.action.channelStartContext() != null || original.action is Action.PlaySelected &&
            original.action.placement == com.ferrex.android.core.companion.wire.Placement.Now && original.expected.context.isChannelSource()) {
            val route = if (issuedResume || original.expected.context != null) "selected" else "channel-start"
            val result = get<ChannelStartReply>("$CONNECTED/commands/${original.operationId.value}/$route") {
                it is ChannelStartReply.Facts && it.validFor(original.operationId, original.expected, original.action)
            }
            if (result is CompanionHttpResult.Failure) return record(original.operationId, result)
            return try {
                val known = withContext(io) { journal.recordChannelFacts(binding.authority, original, (result as CompanionHttpResult.Success).value as ChannelStartReply.Facts) }
                if (!binding.current()) failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.ReadOnly) else CompanionHttpResult.Success(known)
            } catch (_: CompanionJournalConflict) { failure(CompanionHttpFailure.InvalidResponse, CompanionDelivery.ReadOnly) }
            catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.ReadOnly) }
        }
        return record(original.operationId, get("$CONNECTED/commands/${original.operationId.value}") { matches(original, it) })
    }
    private suspend fun record(id: WireUuid, result: CompanionHttpResult<CommandReceipt>): CompanionHttpResult<CommandReceipt> = withContext(io) {
        val receipt = (result as? CompanionHttpResult.Success)?.value
        val settled = receipt?.definiteTerminal() == true ||
            (result is CompanionHttpResult.Failure && result.delivery == CompanionDelivery.Rejected)
        try {
            val stored = journal.transition(binding.authority, id,
                if (settled) CompanionJournalPhase.Settled else CompanionJournalPhase.Uncertain, receipt)
            if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.Uncertain)
            // Never return an older successful receipt after a newer fact was already journaled.
            // A later network failure also cannot reopen a positively settled operation.
            if (stored.receipt != null && (result is CompanionHttpResult.Success || stored.phase == CompanionJournalPhase.Settled ||
                    (result is CompanionHttpResult.Failure && result.delivery == CompanionDelivery.Rejected))) {
                CompanionHttpResult.Success(stored.receipt)
            } else if (stored.phase == CompanionJournalPhase.Settled && result is CompanionHttpResult.Success) {
                failure(CompanionHttpFailure.InvalidResponse, CompanionDelivery.Uncertain)
            } else result
        } catch (_: CompanionJournalConflict) { failure(CompanionHttpFailure.InvalidResponse, CompanionDelivery.Uncertain) }
        catch (_: Exception) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.Uncertain) }
    }
    private fun matches(original: SubmitCommand, receipt: CommandReceipt): Boolean = receipt.version == 1 && receipt.sequence > 0 &&
        receipt.operationId == original.operationId && receipt.expected == original.expected && receipt.action == original.action &&
        receipt.observedWitnessPresent()

    private suspend inline fun <reified T> getBounded(path: String, timeoutMillis: Long, crossinline valid: (T) -> Boolean): CompanionHttpResult<T> =
        execute(path, null, valid, timeoutMillis = timeoutMillis.coerceIn(1, 5_000))
    private suspend inline fun <reified T> get(path: String, crossinline valid: (T) -> Boolean = { true }): CompanionHttpResult<T> =
        execute(path, null, valid)
    private suspend inline fun <reified T> postBounded(path: String, body: String, timeoutMillis: Long,
        crossinline valid: (T) -> Boolean): CompanionHttpResult<T> = execute(path, body, valid, timeoutMillis = timeoutMillis.coerceIn(1, 5_000))
    private suspend inline fun <reified T> post(path: String, body: String, queueCasRejection: Boolean = false,
        crossinline valid: (T) -> Boolean): CompanionHttpResult<T> = execute(path, body, valid, queueCasRejection = queueCasRejection)
    private suspend inline fun <reified T> execute(path: String, body: String?, crossinline valid: (T) -> Boolean,
        method: String = if (body == null) "GET" else "POST", queueCasRejection: Boolean = false, timeoutMillis: Long = 5_000): CompanionHttpResult<T> = withContext(io) {
        if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        // Captured packets are immutable. Never strip stamps from an original packet to send it
        // through a binding that did not negotiate support. A socket disconnect retains support.
        if (body?.contains("\"native_observation_revision\"") == true && !nativeObservationAvailable())
            return@withContext failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        val after = if (method == "GET") CompanionDelivery.ReadOnly else CompanionDelivery.Uncertain
        try {
            val negotiatedPath = if (nativeObservationAvailable() && path.startsWith(CONNECTED) && "native_observation_version=" !in path)
                path + (if ('?' in path) "&" else "?") + "native_observation_version=1" else path
            val builder = binding.request(negotiatedPath)
            builder.method(method, body?.toRequestBody(JSON_MEDIA))
            val request = builder.build()
            if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
            client.newCall(request).also { it.timeout().timeout(timeoutMillis, java.util.concurrent.TimeUnit.MILLISECONDS) }.execute().use { response ->
                if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, after)
                if (!response.isSuccessful) {
                    val delivery = if (method != "GET" && response.code in setOf(400,401,403,404,405,409,410,413,422,429)) CompanionDelivery.Rejected else after
                    val error = readServiceRejection(response)
                    val reviewedCode = error?.code?.takeUnless { it == "queue_changed" && !(queueCasRejection && method == "POST" && response.code == 409 && error.delivery == "rejected") }
                    val actualDelivery = if (method != "GET" && error?.delivery == "uncertain") CompanionDelivery.Uncertain else delivery
                    if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, after)
                    return@withContext CompanionHttpResult.Failure(if (response.isRedirect) CompanionHttpFailure.RedirectRefused else CompanionHttpFailure.Http,
                        actualDelivery, response.code, reviewedCode, error?.blocker)
                }
                val responseBody = response.body ?: return@withContext failure(CompanionHttpFailure.InvalidResponse, after)
                if (responseBody.contentLength() > RESPONSE_LIMIT) return@withContext failure(CompanionHttpFailure.ResponseTooLarge, after)
                val bytes = ByteArrayOutputStream()
                responseBody.byteStream().use { input ->
                    val buffer = ByteArray(8192)
                    while (true) {
                        val count = input.read(buffer)
                        if (count < 0) break
                        if (bytes.size() + count > RESPONSE_LIMIT) return@withContext failure(CompanionHttpFailure.ResponseTooLarge, after)
                        bytes.write(buffer, 0, count)
                    }
                }
                val envelope = connectedJson.parseToJsonElement(bytes.toString(Charsets.UTF_8.name())) as? JsonObject
                    ?: return@withContext failure(CompanionHttpFailure.InvalidResponse, after)
                if (envelope["status"]?.jsonPrimitive?.content != "success" || !envelope.containsKey("data") ||
                    (envelope["error"] != null && envelope["error"] != JsonNull)) return@withContext failure(CompanionHttpFailure.InvalidResponse, after)
                val value = connectedJson.decodeFromJsonElement<T>(envelope.getValue("data"))
                if (!valid(value)) return@withContext failure(CompanionHttpFailure.InvalidResponse, after)
                if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, after)
                CompanionHttpResult.Success(value)
            }
        } catch (_: IOException) { failure(CompanionHttpFailure.Transport, after) }
        catch (_: SerializationException) { failure(CompanionHttpFailure.InvalidResponse, after) }
        catch (_: IllegalArgumentException) { failure(CompanionHttpFailure.InvalidResponse, after) }
        catch (_: IllegalStateException) { failure(CompanionHttpFailure.InvalidResponse, after) }
    }
    /** Bounded, structured codes only; never surface a raw response body or infer a safe retry. */
    private data class ServiceRejection(val code: String, val delivery: String, val blocker: PlaybackBlocker?)
    private fun readServiceRejection(response: okhttp3.Response): ServiceRejection? = runCatching {
        val body = response.body ?: return@runCatching null
        if (body.contentLength() > 4096) return@runCatching null
        val bytes = ByteArrayOutputStream()
        body.byteStream().use { input ->
            val buffer = ByteArray(4097)
            while (true) {
                val count = input.read(buffer)
                if (count < 0) break
                if (bytes.size() + count > 4096) return@runCatching null
                bytes.write(buffer, 0, count)
            }
        }
        val envelope = connectedJson.parseToJsonElement(bytes.toString(Charsets.UTF_8.name())).jsonObject
        val error = envelope.getValue("error").jsonObject
        val code = error.getValue("code").jsonPrimitive.content
        val delivery = error.getValue("delivery").jsonPrimitive.content
        if (envelope.keys != setOf("error") || !error.keys.containsAll(setOf("code", "delivery")) || error.keys.any { it !in setOf("code", "delivery", "blocker") } ||
            code.length > 96 || !code.matches(Regex("[a-z0-9_]+")) || delivery !in setOf("rejected", "uncertain")) null
        else ServiceRejection(code, delivery, error["blocker"]?.takeUnless { it == JsonNull }?.let {
            runCatching { connectedJson.decodeFromJsonElement<PlaybackBlocker>(it) }.getOrNull()
        })
    }.getOrNull()
    companion object {
        private const val C1 = "/api/v1/companion"
        private const val CONNECTED = "$C1/connected"
        private const val RESPONSE_LIMIT = 512 * 1024
        private val JSON_MEDIA = "application/json; charset=utf-8".toMediaType()
        private fun failure(reason: CompanionHttpFailure, delivery: CompanionDelivery) = CompanionHttpResult.Failure(reason, delivery)
        private fun validateRequest(r: SubmitCommand) {
            require(r.version == 1 && r.grantRevision >= 0 && r.expected.snapshotSequence > 0)
            r.expected.fence.validate(); r.expected.context?.validate()
            val issued = Instant.parse(r.issuedAt); val expires = Instant.parse(r.expiresAt)
            require(expires > issued && expires <= issued.plusSeconds(30))
            when (val a = r.action) {
                is Action.Seek -> require(a.positionMs >= 0)
                is Action.SetVolume -> require(a.level in 0..1000)
                is Action.SelectAudio -> require(a.trackId.isNotBlank())
                is Action.PlaySelected -> { if (a.target is StartTarget.OrdinaryMedia) require(a.target.mediaId.playable) else require(a.placement == com.ferrex.android.core.companion.wire.Placement.Now) }
                is Action.QueueMove -> require(a.expectedQueueRevision >= 0)
                is Action.QueueRemove -> require(a.expectedQueueRevision >= 0)
                else -> Unit
            }
        }
    }
}
