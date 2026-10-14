package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.api.AuthInterceptor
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
            base.toString().trimEnd('/') == authority.serverOrigin.trimEnd('/') && bearer.isNotBlank()) { "Invalid companion binding" }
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
            val origin = request.baseUrl.toHttpUrl().toString().trimEnd('/')
            CompanionHttpBinding(CompanionAuthority(origin, accountId, loginGeneration,
                "${request.generation}:${credential.epoch}:${credential.revision}", serverAuthSessionId,
                controllerDeviceSessionId, controllerClientDeviceId), origin, token) {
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
    data class Failure(val reason: CompanionHttpFailure, val delivery: CompanionDelivery, val status: Int? = null, val code: String? = null) : CompanionHttpResult<Nothing>
}
/** Constructed only from a current request and an fsynced journal. No recovered POST constructor. */
class PreparedConnectedCommand private constructor(
    val authority: CompanionAuthority,
    internal val request: SubmitCommand,
    internal val body: String,
) {
    internal val consumed = AtomicBoolean(false)
    val operationId: WireUuid get() = request.operationId
    fun originalBytes(): ByteArray = body.toByteArray(Charsets.UTF_8)
    override fun toString() = "PreparedConnectedCommand(operationId=${operationId.value})"
    companion object {
        internal fun create(authority: CompanionAuthority, request: SubmitCommand, body: String) = PreparedConnectedCommand(authority, request, body)
    }
}

/** Exact C1 + connected routes. No redirect, auth refresh, transparent retry or automatic selection/replay. */
class ConnectedCompanionClient(
    private val binding: CompanionHttpBinding,
    http: OkHttpClient,
    private val journal: CompanionCommandJournal,
    private val io: CoroutineDispatcher = Dispatchers.IO,
) {
    val authority: CompanionAuthority get() = binding.authority
    fun isCurrent(): Boolean = binding.current()
    private val client = http.newBuilder().apply {
        interceptors().clear(); networkInterceptors().clear()
        authenticator(Authenticator.NONE); proxyAuthenticator(Authenticator.NONE); cookieJar(CookieJar.NO_COOKIES)
        followRedirects(false); followSslRedirects(false); retryOnConnectionFailure(false)
    }.build()
    @Volatile private var capabilities: ConnectedServiceCapabilities? = null

    suspend fun capabilities(): CompanionHttpResult<ConnectedServiceCapabilities> {
        capabilities = null
        val result = get<ConnectedServiceCapabilities>("$CONNECTED/capabilities")
        if (result is CompanionHttpResult.Success) {
            if (result.value.version != 1) return failure(CompanionHttpFailure.InvalidResponse, CompanionDelivery.ReadOnly)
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
    suspend fun state(grant: ConnectedGrant): CompanionHttpResult<ReceiverSnapshot?> = get("$CONNECTED/grants/${grant.grantId.value}/state") {
        it == null || runCatching { it.validate(); it.fence.incarnation == grant.targetIncarnation }.getOrDefault(false)
    }

    suspend fun publish(incarnation: WireUuid, snapshot: ReceiverSnapshot): CompanionHttpResult<ReceiverSnapshot> {
        if (snapshot.fence.incarnation != incarnation || runCatching { snapshot.validate() }.isFailure)
            return failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched)
        return execute("$CONNECTED/receivers/${incarnation.value}/state", connectedJson.encodeToString(snapshot),
            { it == snapshot }, method = "PUT")
    }
    suspend fun localEvent(incarnation: WireUuid, request: LocalSupersession): CompanionHttpResult<Long> =
        post("$CONNECTED/receivers/${incarnation.value}/local-events", connectedJson.encodeToString(request)) { it >= 0 }

    /** Own-session factual counters only; never an executable incarnation restore or Play. */
    suspend fun enrollment(incarnation: WireUuid): CompanionHttpResult<ReceiverEnrollment> =
        get("$CONNECTED/receivers/${incarnation.value}/enrollment") {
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
    suspend fun prepare(request: SubmitCommand): CompanionHttpResult<PreparedConnectedCommand> = withContext(io) {
        if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        if (authority.serverAuthSessionId == null || authority.controllerDeviceSessionId == null || authority.controllerClientDeviceId == null)
            return@withContext failure(CompanionHttpFailure.MissingIdentity, CompanionDelivery.NotDispatched)
        try {
            listOf(authority.serverAuthSessionId, authority.controllerDeviceSessionId, authority.controllerClientDeviceId).forEach { WireUuid(requireNotNull(it)) }
            validateRequest(request)
            val body = connectedJson.encodeToString(request)
            require(body.toByteArray().size <= 65_536)
            journal.prepare(binding.authority, body, request)
            if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
            CompanionHttpResult.Success(PreparedConnectedCommand.create(binding.authority, request, body))
        } catch (_: DateTimeException) { failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched) }
        catch (_: IOException) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.NotDispatched) }
        catch (_: IllegalStateException) { failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.NotDispatched) }
        catch (_: IllegalArgumentException) { failure(CompanionHttpFailure.InvalidRequest, CompanionDelivery.NotDispatched) }
    }

    /** Current service advertises command_lifecycle=false/actions=[]; this refuses before HTTP. */
    suspend fun submit(prepared: PreparedConnectedCommand): CompanionHttpResult<CommandReceipt> {
        if (!binding.current() || prepared.authority != binding.authority) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        val advertised = capabilities
        if (advertised?.commandLifecycle != true || prepared.request.action.actionKind() !in advertised.actions) {
            return failure(CompanionHttpFailure.Unavailable, CompanionDelivery.NotDispatched)
        }
        if (!prepared.consumed.compareAndSet(false, true)) return failure(CompanionHttpFailure.AlreadyConsumed, CompanionDelivery.NotDispatched)
        try {
            withContext(io) { journal.transition(binding.authority, prepared.operationId, CompanionJournalPhase.DispatchIntent) }
        } catch (_: Exception) { return failure(CompanionHttpFailure.JournalUnavailable, CompanionDelivery.NotDispatched) }
        val result: CompanionHttpResult<CommandReceipt>
        try {
            result = post("$CONNECTED/commands", prepared.body) { receipt -> matches(prepared.request, receipt) }
        } catch (cancelled: CancellationException) {
            withContext(NonCancellable + io) { runCatching { journal.transition(binding.authority, prepared.operationId, CompanionJournalPhase.Uncertain) } }
            throw cancelled
        }
        return record(prepared.operationId, result)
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
    suspend fun readback(prepared: PreparedConnectedCommand): CompanionHttpResult<CommandReceipt> = readback(prepared.authority, prepared.request)
    suspend fun readback(recovered: RecoveredCompanionCommand): CompanionHttpResult<CommandReceipt> = readback(recovered.authority, recovered.original)
    private suspend fun readback(authority: CompanionAuthority, original: SubmitCommand): CompanionHttpResult<CommandReceipt> {
        if (authority.recoveryScope != binding.authority.recoveryScope) return failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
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
        (receipt.execution != Execution.Observed || (receipt.executionId != null && receipt.observed != null))

    private suspend inline fun <reified T> get(path: String, crossinline valid: (T) -> Boolean = { true }): CompanionHttpResult<T> =
        execute(path, null, valid)
    private suspend inline fun <reified T> post(path: String, body: String, crossinline valid: (T) -> Boolean): CompanionHttpResult<T> =
        execute(path, body, valid)
    private suspend inline fun <reified T> execute(path: String, body: String?, crossinline valid: (T) -> Boolean,
                                                method: String = if (body == null) "GET" else "POST"): CompanionHttpResult<T> = withContext(io) {
        if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
        val after = if (method == "GET") CompanionDelivery.ReadOnly else CompanionDelivery.Uncertain
        try {
            val builder = binding.request(path)
            builder.method(method, body?.toRequestBody(JSON_MEDIA))
            val request = builder.build()
            if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, CompanionDelivery.NotDispatched)
            client.newCall(request).execute().use { response ->
                if (!binding.current()) return@withContext failure(CompanionHttpFailure.BindingChanged, after)
                if (!response.isSuccessful) {
                    val delivery = if (method != "GET" && response.code in setOf(400,401,403,404,405,409,410,413,422,429)) CompanionDelivery.Rejected else after
                    return@withContext CompanionHttpResult.Failure(if (response.isRedirect) CompanionHttpFailure.RedirectRefused else CompanionHttpFailure.Http, delivery, response.code)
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
