package com.ferrex.android.core.connection

import android.os.SystemClock
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.api.AuthRequestBinding
import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.core.api.FerrexApi
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.api.SetupStatus
import com.ferrex.android.core.api.TokenRefreshAuthenticator
import com.ferrex.android.core.auth.AuthManager
import com.ferrex.android.core.auth.ConnectResult
import com.ferrex.android.core.collections.CollectionSaveController
import com.ferrex.android.core.collections.CollectionSaveStore
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.ContentAccessSnapshot
import com.ferrex.android.core.contentaccess.verifyContentAccess
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.playback.elapsedNow
import com.ferrex.presentation.core.Authority
import com.ferrex.presentation.core.ClearScope
import com.ferrex.presentation.core.ConnectionActionKind
import com.ferrex.presentation.core.ConnectionCapabilities
import com.ferrex.presentation.core.ConnectionEffect
import com.ferrex.presentation.core.ConnectionEvent
import com.ferrex.presentation.core.ConnectionFailure
import com.ferrex.presentation.core.ConnectionResult
import com.ferrex.presentation.core.ConnectionState
import com.ferrex.presentation.core.ConnectionView
import com.ferrex.presentation.core.Now
import com.ferrex.presentation.ffi.ConnectionLifecycleHandle
import com.ferrex.presentation.ffi.connectionLifecycleSlot
import java.security.SecureRandom
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

/** What the phone and TV can execute (I4): every recovery action but Quit. */
val ANDROID_CONNECTION_CAPABILITIES = ConnectionCapabilities(canQuit = false, canChangeServer = true,
    canResetConnection = true, canExportDiagnostics = true, canClearCache = true)

/** The longest any lifecycle request may take; it then reports `Network`. */
const val CONNECTION_REQUEST_TIMEOUT_MS = 15_000L

/** How much the boot-minus-uptime gap must grow between two samples to count as a suspend. */
const val RESUME_GAP_US = 2_000_000L

data class ConnectionOffer(val revision: Long, val text: String)

/** Keep ordinary HTTP profiles on their existing normalization path and avoid loading JNI. */
internal fun isConnectionCodeLink(value: String): Boolean =
    value.trim().substringBefore('?').substringBefore('#').contains("/ferrex-connect/join/")

/** Who signed in, as the login flow or the last validation read it natively. */
data class SignedInIdentity(val user: CurrentUser, val requiresPinSetup: Boolean, val loginGeneration: String?)

/** The session the connection lifecycle bound (D6), with what was read about it natively. */
data class SignedInSession(
    val authority: Authority,
    val identity: SignedInIdentity,
    val view: ConnectionView,
    /** Counts `AuthorityRestored`: the reads on screen are refreshed each time it changes. */
    val restorations: Long = 0,
) {
    val serverUrl: String get() = authority.server
    val user: CurrentUser get() = identity.user
    val requiresPinSetup: Boolean get() = identity.requiresPinSetup
    val loginGeneration: String? get() = identity.loginGeneration
    /**
     * The text key native fences compare: the lifecycle's epoch, the only session fence, under the
     * stored login, so state saved under it across a restart never reaches another login.
     */
    val sessionKey: String get() = "${loginGeneration.orEmpty()}#${authority.epoch}"
    /** Network actions (playback, watch updates, saves) may start (D8). */
    val online: Boolean get() = view.networkActions
}

/**
 * The phone and TV host of the shared connection lifecycle (D6, user plan 2.5).
 *
 * [ConnectionLifecycleHandle] decides the connection: it reads the stored session, probes the
 * server, validates the session, verifies content access and only then mints the [Authority]
 * every controller runs under. This host keeps the native half: it runs each effect on the
 * existing executors (auth storage, the setup-status read, the OkHttp authenticator's
 * single-flight refresh, the lease request), reports each result, routes the authority signals
 * (collection save here, navigation and play intent through [session]) and publishes the access
 * the lifecycle accepted to the native caches.
 *
 * Steps run on [scope]'s thread (main in the app), one at a time: an event sent while a step's
 * effects run is stepped after them. Requests run on [io] and report `Network` after
 * [CONNECTION_REQUEST_TIMEOUT_MS]. One timer is re-armed to each step's `wake_at_us`.
 */
class ConnectionHost(
    private val auth: AuthManager,
    private val api: FerrexApi,
    private val authenticator: TokenRefreshAuthenticator,
    private val interceptor: AuthInterceptor,
    /** The verification request's client (no cache, no redirects). */
    private val verification: okhttp3.OkHttpClient,
    /** Where the lifecycle's persisted slot lives (I5). */
    private val slot: CollectionSaveStore,
    private val scope: CoroutineScope,
    private val serverConfig: ServerConfig,
    private val collections: () -> CollectionSaveController? = { null },
    /** Native consequences of losing a published grant: resident data and the scope's caches. */
    private val accessLost: (ServerCacheScope?) -> Unit = {},
    private val clearCache: (server: String, account: String?) -> Unit = { _, _ -> },
    private val io: CoroutineContext = Dispatchers.IO,
    private val clock: () -> Now = ::elapsedNow,
    /** Suspended time so far: the suspend-inclusive clock minus uptime, in microseconds. */
    private val suspendedUs: () -> Long = { (SystemClock.elapsedRealtime() - SystemClock.uptimeMillis()) * 1_000L },
    private val seed: Long = SecureRandom().nextLong(),
    private val refreshNetwork: () -> Unit = serverConfig::networkChanged,
    private val resolveLink: suspend (String) -> String = {
        com.ferrex.connectivity.resolveConnectionLink(it).savedEndpoint
    },
) {
    private val handle = ConnectionLifecycleHandle()
    private val viewFlow = MutableStateFlow<ConnectionView?>(null)
    private val sessionFlow = MutableStateFlow<SignedInSession?>(null)
    private val setupFlow = MutableStateFlow<SetupStatus?>(null)
    private val pickerFlow = MutableStateFlow(false)
    private val inputFlow = MutableStateFlow<ConnectionOffer?>(null)
    private val lookupFlow = MutableStateFlow(false)
    private val diagnosticsFlow = MutableSharedFlow<Unit>(extraBufferCapacity = 1)
    private val noticeFlow = MutableStateFlow<String?>(null)

    /** The lifecycle's latest view; none until it starts. */
    val view: StateFlow<ConnectionView?> = viewFlow.asStateFlow()
    /** The bound session, while one is: the authority signals reach navigation and play intent here. */
    val session: StateFlow<SignedInSession?> = sessionFlow.asStateFlow()
    /** What the lifecycle's last answered probe read, for the login flow (its only reachability check). */
    val setup: StateFlow<SetupStatus?> = setupFlow.asStateFlow()
    /** The server picker the lifecycle opened is waiting for a choice. */
    val pickerOpen: StateFlow<Boolean> = pickerFlow.asStateFlow()
    val offeredConnection: StateFlow<ConnectionOffer?> = inputFlow.asStateFlow()
    val lookingUp: StateFlow<Boolean> = lookupFlow.asStateFlow()
    /** Each `OpenDiagnostics`. */
    val diagnostics: SharedFlow<Unit> = diagnosticsFlow
    /** What the login flow shows first: why the host ended the session it replaced (desktop `LoginNotice`). */
    val notice: StateFlow<String?> = noticeFlow.asStateFlow()

    private var started = false
    private var stepping = false
    private val queue = ArrayDeque<() -> Unit>()
    private var timer: Job? = null
    private var persisting: Job? = null
    private var authority: Authority? = null
    private var identity: SignedInIdentity? = null
    /** The typed snapshot of the verification just reported, and of the access the lifecycle accepted. */
    private var verified: ContentAccessSnapshot? = null
    private var accepted: ContentAccessSnapshot? = null
    private var picker: ULong? = null
    private var choiceRevision = 0L
    private var committing: ULong? = null
    private var restorations = 0L
    /** The highest epoch a request or authority named: requests outside the lifecycle are stamped with it. */
    @Volatile private var epoch = 1uL
    /** The credential revision a reported 401 answered, while that report is stepped (C2). */
    private var reported: Long? = null
    private var suspended: Long? = null
    /** Held for the next login flow the lifecycle starts, which consumes it. */
    private var pendingNotice: String? = null
    /** Collection save's signals of this step, sent once the step's access is published. */
    private val saves = ArrayList<(CollectionSaveController) -> Unit>()

    init {
        authenticator.onUnauthorized = { epoch, revision -> unauthorized(epoch.toULong(), revision) }
        interceptor.onUnreachable = { epoch -> unreachable(epoch.toULong()) }
        interceptor.onRefused = ::refused
        ContentAccessAuthority.onStale = { epoch -> send(ConnectionEvent.AccessStale(epoch.toULong())) }
    }

    /** `Start` with the host's only randomness, then the persisted slot, before the stored session reports. */
    fun start() {
        if (started) return
        started = true
        scope.launch {
            serverConfig.observePaths { path, current ->
                val observed = epoch
                post {
                    if (!current() || epoch != observed) return@post
                    // Ignore a normal first dial. A first success *after*
                    // startup failed can already shorten a transport wait.
                    if (!path.available) step(ConnectionEvent.Unreachable(observed))
                    else if (path.generation > 1uL || view.value?.state is ConnectionState.Unavailable) {
                        step(ConnectionEvent.DirectPathRestored(observed))
                    }
                }
            }
        }
        scope.launch {
            val stored = withContext(io) { slot.load() } ?: ByteArray(0)
            post {
                suspended = suspendedUs()
                step(ConnectionEvent.Start(seed.toULong(), ANDROID_CONNECTION_CAPABILITIES))
                step(ConnectionEvent.Restored(connectionLifecycleSlot(), stored))
            }
        }
    }

    /** The user took a recovery action; anything not listed and enabled is ignored. */
    fun activate(action: ConnectionActionKind) = send(ConnectionEvent.Activate(action))

    /** The platform reports a usable network again. */
    fun networkAvailable() = post {
        refreshNetwork()
        step(ConnectionEvent.NetworkAvailable)
    }

    /** The app came to the foreground, with the suspend it slept through since the last sample. */
    fun resumed() = post {
        val now = suspendedUs()
        val slept = suspended?.let { now - it }?.takeIf { it >= RESUME_GAP_US } ?: 0L
        suspended = now
        if (slept > 0L) refreshNetwork()
        step(ConnectionEvent.Resumed(slept.toULong()))
    }

    /**
     * A 401 answered the current token on a request outside the lifecycle, sent under [epoch] with
     * credential [revision]. The refresh it causes joins the one the authenticator runs for it (C2).
     */
    fun unauthorized(epoch: ULong, revision: Long) = post {
        reported = revision
        step(ConnectionEvent.Unauthorized(epoch))
        reported = null
    }

    /**
     * A request outside the lifecycle that sent [credential] on a client without the 401 hook was
     * refused. A 403 says access changed (`AccessStale`). A 401 is `Unauthorized` only while that
     * credential is still the current one; on a token already replaced the next request sends the
     * new one, so it causes no second refresh (C2).
     */
    fun refused(credential: AuthRequestBinding, status: Int) {
        val epoch = credential.connectionEpoch.toULong()
        if (status == 403) send(ConnectionEvent.AccessStale(epoch))
        else if (status == 401 && interceptor.isCredentialCurrent(credential)) unauthorized(epoch, credential.revision)
    }

    /** A request outside the lifecycle, sent under [epoch], got no answer. */
    fun unreachable(epoch: ULong) = send(ConnectionEvent.Unreachable(epoch))

    /** The login flow signed [identity] in to [server] and stored the tokens (D6 `SignedIn`). */
    fun signedIn(server: String, identity: SignedInIdentity) = post {
        this.identity = identity
        val before = epoch
        step(ConnectionEvent.SignedIn(ServerConfig.normalize(server), identity.user.id))
        // The lifecycle took the login (its verification names the new epoch): its picker closed.
        if (epoch > before) closePicker()
    }

    /** The native session ended with its stored credentials being cleared (D6 `CredentialsCleared`), for [notice]. */
    fun credentialsCleared(notice: String? = null) = post {
        pendingNotice = notice
        step(ConnectionEvent.CredentialsCleared)
    }

    /**
     * The address editor's choice. It goes through the lifecycle's picker (opened here when none is):
     * the native executor stores the server and fences every bound request, then reports
     * `ServerChosen`, and the next publication drops the old session's resident data and caches.
     * The current address entered again keeps the services: an error the editor shows.
     */
    suspend fun chooseServer(url: String): ConnectResult {
        if (url.length > 32 * 1024 || url.contains("/__ferrex_connect/"))
            return ConnectResult.Error("Ask the owner for a Ferrex connection link.")
        val opened = CompletableDeferred<Triple<ULong, ULong, Long>?>()
        post {
            if (committing != null) { opened.complete(null); return@post }
            if (picker == null) step(ConnectionEvent.Activate(ConnectionActionKind.CHANGE_SERVER))
            choiceRevision++
            lookupFlow.value = picker != null && isConnectionCodeLink(url)
            opened.complete(picker?.let { Triple(it, epoch, choiceRevision) })
        }
        val (op, ownerEpoch, revision) = opened.await()
            ?: return ConnectResult.Error("Ferrex can't change the server right now. Try again in a moment.")
        val destination = try {
            if (isConnectionCodeLink(url)) withContext(io) { resolveLink(url) } else url
        } catch (cancel: CancellationException) {
            post { if (revision == choiceRevision) { choiceRevision++; lookupFlow.value = false } }
            throw cancel
        } catch (_: Exception) {
            post { if (revision == choiceRevision) lookupFlow.value = false }
            return ConnectResult.Error("Could not look up that connection. Check the code link or ask the owner for a new one.")
        }
        val accepted = CompletableDeferred<kotlinx.coroutines.Deferred<ConnectResult>?>()
        // The host's scope, not the caller's: a server stored natively is reported even when the
        // editor that asked is gone. An error (the current address again, storage) keeps the editor
        // open to show it; leaving it reports `Cancelled` ([pickerCancelled]): the services were kept.
        post {
            if (picker != op || epoch != ownerEpoch || choiceRevision != revision || committing != null) {
                accepted.complete(null)
                return@post
            }
            lookupFlow.value = false
            committing = op
            accepted.complete(scope.async(io) {
                try {
                    auth.chooseServer(destination).also { result ->
                        post {
                            if (committing == op) committing = null
                            if (picker == op && result is ConnectResult.Success) {
                                closePicker()
                                step(ConnectionEvent.Effect(op, ConnectionResult.ServerChosen(result.serverUrl)))
                            }
                        }
                    }
                } finally {
                    post { if (committing == op) committing = null }
                }
            })
        }
        return accepted.await()?.await() ?: ConnectResult.Error("Connection request is no longer current.")
    }

    /** A scanned public link only opens/prefills the chooser; Connect remains an explicit action. */
    fun offerConnectionLink(value: String?) {
        if (value == null || value.length > 32 * 1024 || !value.startsWith("ferrex://connect/v1/")) return
        post {
            if (committing != null) return@post
            choiceRevision++
            lookupFlow.value = false
            inputFlow.value = ConnectionOffer(choiceRevision, value)
            openOfferedConnection()
        }
    }

    private fun openOfferedConnection() {
        if (inputFlow.value != null && picker == null && committing == null &&
            viewFlow.value?.actions?.any { it.kind == ConnectionActionKind.CHANGE_SERVER &&
                it.availability == com.ferrex.presentation.core.Availability.Enabled } == true)
            step(ConnectionEvent.Activate(ConnectionActionKind.CHANGE_SERVER))
    }

    /**
     * The login flow reads the server's setup again, for a server that still needs setup. It is not
     * a reachability check: the lifecycle's probe already chose the login flow.
     */
    fun refreshSetup() {
        val server = (viewFlow.value?.state as? ConnectionState.SignedOut)?.server ?: return
        scope.launch {
            val status = withContext(io) { api.getSetupStatus(server) }
            if (status is ApiResult.Success && (viewFlow.value?.state as? ConnectionState.SignedOut)?.server == server)
                setupFlow.value = status.data
        }
    }

    /** The picker closed without a choice. */
    fun pickerCancelled() = post {
        if (committing != null) return@post
        val op = picker ?: return@post
        closePicker()
        step(ConnectionEvent.Effect(op, ConnectionResult.Cancelled))
    }

    private fun closePicker() {
        choiceRevision++
        lookupFlow.value = false
        inputFlow.value = null
        picker = null
        pickerFlow.value = false
    }

    private fun send(event: ConnectionEvent) = post { step(event) }

    /** Run [block] on the host's thread, after the step in progress. */
    private fun post(block: () -> Unit) {
        scope.launch {
            queue.addLast(block)
            if (stepping) return@launch
            stepping = true
            try {
                while (queue.isNotEmpty()) queue.removeFirst().invoke()
            } finally {
                stepping = false
            }
        }
    }

    private fun step(event: ConnectionEvent) {
        val now = clock()
        val step = handle.step(event, now)
        step.view?.let { viewFlow.value = it }
        arm(step.wakeAtUs, now)
        for (effect in step.effects) execute(effect)
        reflect()
        collections()?.let { save -> saves.forEach { it(save) } }
        saves.clear()
        openOfferedConnection()
    }

    /** One timer, re-armed to the newest wake; none cancels it. A tick acts only on what is due. */
    private fun arm(wakeAtUs: ULong?, now: Now) {
        timer?.cancel()
        timer = wakeAtUs?.let { wake ->
            val ms = (wake.toLong() - now.monoUs.toLong()).coerceAtLeast(0L) / 1_000L + 1L
            scope.launch {
                delay(ms)
                send(ConnectionEvent.Tick)
            }
        }
    }

    private fun execute(effect: ConnectionEffect) {
        when (effect) {
            is ConnectionEffect.ReadStoredSession -> request(effect.op) {
                val (server, account) = auth.readStoredSession()
                ConnectionResult.StoredSession(server, account) to {}
            }
            is ConnectionEffect.ProbeServer -> request(effect.op, effect.epoch) {
                when (val status = api.getSetupStatus(effect.server)) {
                    is ApiResult.Success -> ConnectionResult.Reachable to { setupFlow.value = status.data }
                    else -> failed(status) to {}
                }
            }
            is ConnectionEffect.ValidateSession -> request(effect.op, effect.epoch) {
                when (val validated = auth.validateSession()) {
                    is ApiResult.Success -> ConnectionResult.Validated(validated.data.user.id) to { identity = validated.data }
                    else -> failed(validated) to {}
                }
            }
            is ConnectionEffect.Refresh -> {
                val since = reported
                request(effect.op, effect.epoch) { authenticator.refresh(since) to {} }
            }
            is ConnectionEffect.VerifyAccess -> {
                // Capture route and credential together before the worker hop.
                val credential = runCatching { interceptor.bindAuthRequest(effect.server) }.getOrNull()
                request(effect.op, effect.epoch) {
                    if (credential == null || !interceptor.isCurrent(credential))
                        return@request ConnectionResult.Failed(ConnectionFailure.Network) to {}
                    val bearer = credential.bearer
                    if (bearer == null)
                        return@request ConnectionResult.Failed(ConnectionFailure.Http(401.toUShort())) to {}
                    if (!serverConfig.prepareVerification(effect.server, credential.baseUrl) ||
                        !interceptor.isCurrent(credential))
                        return@request ConnectionResult.Failed(ConnectionFailure.Network) to {}
                    val answer = verifyContentAccess(verification, credential.baseUrl, bearer, effect.nonce, clock,
                        com.ferrex.android.core.api.ServerConfig.expectedServerId(effect.server))
                    answer.result to { if (interceptor.isCurrent(credential)) verified = answer.snapshot }
                }
            }
            is ConnectionEffect.ClearSession -> request(effect.op) {
                auth.clearSession(connection = effect.scope == ClearScope.CONNECTION)
                ConnectionResult.Done to {}
            }
            is ConnectionEffect.OpenServerPicker -> {
                picker = effect.op
                pickerFlow.value = true
            }
            ConnectionEffect.OpenDiagnostics -> diagnosticsFlow.tryEmit(Unit)
            is ConnectionEffect.ClearCache -> scope.launch(io) { clearCache(effect.server, effect.account) }
            // Not offered: the phone and TV do not quit (capabilities).
            ConnectionEffect.QuitApp -> Unit
            is ConnectionEffect.Persist -> if (effect.slot == connectionLifecycleSlot()) {
                val previous = persisting
                persisting = scope.launch(io) {
                    previous?.join()
                    slot.save(effect.bytes)
                }
            }
            is ConnectionEffect.AuthorityChanged -> {
                authority = effect.authority
                accepted = null
                saves += { it.bind(effect.authority) }
            }
            // Save is not bound again: it keeps its operations, and each unknown one is checked.
            is ConnectionEffect.AuthorityRestored -> {
                authority = effect.authority
                restorations++
                saves += { it.restored() }
            }
            // A foreground with nothing lost: only unresolved saves take their check step (D24).
            is ConnectionEffect.Foregrounded -> {
                authority = effect.authority
                saves += { it.resumed() }
            }
        }
    }

    /**
     * Run one request on [io]; its result, and what it read natively, come back on the host's thread.
     * A timeout reports `Network`, so every request ends with a result.
     */
    private fun request(op: ULong, epoch: ULong = 0uL, run: suspend () -> Pair<ConnectionResult, () -> Unit>) {
        if (epoch > this.epoch) this.epoch = epoch
        val answer = scope.async(io) { runCatching { run() } }
        scope.launch {
            val outcome = withTimeoutOrNull(CONNECTION_REQUEST_TIMEOUT_MS) { answer.await() }
            val (result, keep) = when {
                outcome == null -> {
                    answer.cancel()
                    ConnectionResult.Failed(ConnectionFailure.Network) to {}
                }
                outcome.exceptionOrNull() is CancellationException -> return@launch
                else -> outcome.getOrElse { ConnectionResult.Failed(ConnectionFailure.Invalid) to {} }
            }
            post {
                // The lifecycle will also discard obsolete effects, but the
                // host must fence its setup, identity and snapshot writes first.
                if (handle.awaitsRead(op)) keep()
                step(ConnectionEvent.Effect(op, result))
            }
        }
    }

    /** After every step: publish the accepted access and the bound session. */
    private fun reflect() {
        val view = viewFlow.value ?: return
        val state = view.state
        if (state is ConnectionState.Ready && verified?.shared() == state.access) accepted = verified
        verified = null
        val bound = authority
        if (bound != null && bound.epoch > epoch) epoch = bound.epoch
        interceptor.connectionEpoch = epoch.toLong()
        if (state is ConnectionState.SignedOut || state is ConnectionState.LoginExpired || state is ConnectionState.NoServer) identity = null
        // The login flow starts on SignedOut or LoginExpired and takes the held notice; it ends with that flow.
        val login = state is ConnectionState.SignedOut || state is ConnectionState.LoginExpired
        noticeFlow.value = if (login) pendingNotice ?: noticeFlow.value else null
        if (login) pendingNotice = null
        val usable = state is ConnectionState.Ready || state is ConnectionState.Unavailable && state.cached
        publishAccess(bound, accepted.takeIf { usable && bound != null })
        val known = identity?.takeIf { bound != null && it.user.id == bound.account }
        sessionFlow.value = if (bound != null && known != null) SignedInSession(bound, known, view, restorations) else null
    }

    /**
     * The grant the caches read. A session that ended or was replaced (sign-out, another server or
     * login, a new epoch) loses its scope's resident data and caches even when no grant was
     * published at that moment, so nothing read under it renders under the next one.
     */
    private fun publishAccess(bound: Authority?, snapshot: ContentAccessSnapshot?) {
        val before = ContentAccessAuthority.state.value
        val epoch = bound?.epoch?.toLong() ?: before.epoch
        val ended = before.serverUrl != null && (bound == null || before.epoch != epoch)
        val lost = ended || before.snapshot != null && (snapshot == null || before.snapshot.cacheKey != snapshot.cacheKey)
        val lostScope = if (lost) ServerCacheScope.fromOrNull(before.serverUrl, before.userId) else null
        ContentAccessAuthority.publish(bound?.server, bound?.account, snapshot, epoch)
        if (lost) scope.launch(io) { accessLost(lostScope) }
    }
}

private fun failed(result: ApiResult<*>) = ConnectionResult.Failed(when (result) {
    is ApiResult.HttpError -> ConnectionFailure.Http(result.code.toUShort())
    is ApiResult.NetworkError -> ConnectionFailure.Network
    else -> ConnectionFailure.Invalid
})

/** The typed snapshot as the shared core reads it. */
internal fun ContentAccessSnapshot.shared() = com.ferrex.presentation.core.AccessSnapshot(accountId, serverId,
    policyRevision, corpusRevision, permittedLibraryIds, verifiedAt, expiresAt)

/** The server a lifecycle state names, if any. */
val ConnectionState.serverOrNull: String? get() = when (this) {
    is ConnectionState.NoServer -> null
    is ConnectionState.Connecting -> server
    is ConnectionState.SignedOut -> server
    is ConnectionState.Ready -> authority.server
    is ConnectionState.Unavailable -> server
    is ConnectionState.LoginExpired -> server
    is ConnectionState.AccessRejected -> server
    is ConnectionState.ClockMismatch -> server
}
