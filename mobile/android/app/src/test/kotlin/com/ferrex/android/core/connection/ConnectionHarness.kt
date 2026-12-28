package com.ferrex.android.core.connection

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.api.FerrexApiClient
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.api.TokenRefreshAuthenticator
import com.ferrex.android.core.auth.AuthDurabilityCoordinator
import com.ferrex.android.core.auth.AuthManager
import com.ferrex.android.core.auth.AuthSessionRecord
import com.ferrex.android.core.auth.AuthStorage
import com.ferrex.android.core.collections.CollectionAddRequest
import com.ferrex.android.core.collections.CollectionAddResponse
import com.ferrex.android.core.collections.CollectionAuthority
import com.ferrex.android.core.collections.CollectionCaller
import com.ferrex.android.core.collections.CollectionIdentity
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.collections.CollectionMember
import com.ferrex.android.core.collections.CollectionOwner
import com.ferrex.android.core.collections.CollectionRemoveRequest
import com.ferrex.android.core.collections.CollectionSaveController
import com.ferrex.android.core.collections.CollectionSaveTarget
import com.ferrex.android.core.collections.CollectionSnapshot
import com.ferrex.android.core.collections.CollectionSummary
import com.ferrex.android.core.collections.CollectionTransport
import com.ferrex.android.core.collections.CollectionVersion
import com.ferrex.android.core.collections.InMemoryCollectionSaveStore
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.library.LibraryDiskCache
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.LibraryKind
import com.ferrex.android.core.library.LibraryRepository
import com.ferrex.android.core.library.OkHttpLibrarySyncTransport
import com.ferrex.android.core.library.toFlatBufferUuid
import com.ferrex.presentation.core.ConnectionState
import com.ferrex.presentation.core.Now
import com.google.flatbuffers.FlatBufferBuilder
import ferrex.common.LibraryType
import ferrex.library.Library
import ferrex.library.LibraryList
import java.io.File
import java.time.Instant
import java.util.Collections
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestCoroutineScheduler
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import okhttp3.mockwebserver.SocketPolicy
import okio.Buffer

internal const val ACCOUNT = "10000000-0000-4000-8000-0000000000a1"
internal const val OTHER_ACCOUNT = "10000000-0000-4000-8000-0000000000a2"
internal const val LIBRARY = "10000000-0000-4000-8000-0000000000b1"
internal const val KEEP_COLLECTION = "636f6c6c-0000-4000-8000-000000000001"

/**
 * A Ferrex server on MockWebServer: setup status, the current user, the lease, the refresh, device
 * login and the library list, with the faults a test injects as it goes (C1–C8). Each arrival is
 * recorded with the host's clock at the moment it arrived.
 */
internal class FakeServer(private val user: String = ACCOUNT, private val leaseSeconds: Long = 3600,
                          private val libraryName: String = "Movies") {
    class Arrival(val path: String, val method: String, val bearer: String?, val hostMs: Long, val headers: okhttp3.Headers)

    val server = MockWebServer()
    val arrivals: MutableList<Arrival> = Collections.synchronizedList(mutableListOf())
    val refreshes = AtomicInteger()
    /** The host's virtual clock, in ms, stamped on each arrival. */
    @Volatile var hostClock: () -> Long = { 0L }
    /** The access token the server accepts for [user]. */
    @Volatile var token = "stored-access"
    /** Other accounts' tokens, as a password login issues them. */
    val tokens = ConcurrentHashMap<String, String>()
    /** Password logins: username to (account, its access token). */
    val logins = ConcurrentHashMap<String, Pair<String, String>>()
    @Volatile var verifyStatus = 200
    @Volatile var storyDisabled = false
    @Volatile var storyTools = false
    /** Every request goes unanswered (the connection is reset at once). */
    @Volatile var down = false
    /** Verification answers are cut off mid-body. */
    @Volatile var cutAccess = false
    /** The server clock's offset from the client's. */
    @Volatile var skewMs = 0L
    /** Verifications are answered without the v2 lease. */
    @Volatile var legacy = false
    @Volatile var refuseRefresh = false
    /** The next refresh answer waits for this latch; [refreshStarted] counts down when it arrives. */
    @Volatile var holdRefresh: CountDownLatch? = null
    val refreshStarted = CountDownLatch(1)
    /** A test's own routes, consulted first. */
    @Volatile var route: (RecordedRequest) -> MockResponse? = { null }

    init {
        server.dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse {
                val bearer = request.getHeader("Authorization")?.removePrefix("Bearer ")
                arrivals += Arrival(request.path.orEmpty().substringBefore('?'), request.method.orEmpty(), bearer, hostClock(), request.headers)
                if (down) return MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST)
                route(request)?.let { return it }
                val account = if (bearer != null && bearer == token) user else bearer?.let(tokens::get)
                return when (request.path) {
                    "/api/v1/setup/status" -> ok("""{"needs_setup":false,"has_admin":true}""")
                    "/api/v1/users/me" -> if (account == null) MockResponse().setResponseCode(401)
                        else ok("""{"id":"$account","username":"${if (account == user) "viewer" else "other"}"}""")
                    "/api/v1/users/me/content-access" -> when {
                        verifyStatus != 200 -> MockResponse().setResponseCode(verifyStatus)
                        account == null -> MockResponse().setResponseCode(401)
                        cutAccess -> lease(account, request).setSocketPolicy(SocketPolicy.DISCONNECT_DURING_RESPONSE_BODY)
                        else -> lease(account, request).apply {
                            if (storyDisabled) setHeader("X-Ferrex-Story", "off")
                            if (storyTools) setHeader("X-Ferrex-Story-Tools", "1")
                        }
                    }
                    "/api/v1/auth/refresh" -> {
                        refreshes.incrementAndGet()
                        refreshStarted.countDown()
                        holdRefresh?.await(10, TimeUnit.SECONDS)
                        if (refuseRefresh) MockResponse().setResponseCode(401)
                        else ok("""{"access_token":"$token","refresh_token":"$token-refresh","expires_in":3600,"user_id":"$user"}""")
                    }
                    "/api/v1/auth/device/login" -> {
                        val name = Regex("\"username\":\"([^\"]*)\"").find(request.body.readUtf8())?.groupValues?.get(1)
                        val (id, issued) = logins[name] ?: return MockResponse().setResponseCode(401)
                        tokens[issued] = id
                        ok("""{"access_token":"$issued","refresh_token":"$issued-refresh","expires_in":3600,"user_id":"$id"}""")
                    }
                    "/api/v1/libraries" -> if (account == null) MockResponse().setResponseCode(401)
                        else MockResponse().setHeader("Content-Type", "application/x-flatbuffers")
                            .setBody(Buffer().write(libraryList(LibraryInfo(LIBRARY, libraryName, LibraryKind.Movies))))
                    else -> MockResponse().setResponseCode(404)
                }
            }
        }
        server.start()
    }

    val url: String = ServerConfig.normalize(server.url("/").toString())
    fun paths() = synchronized(arrivals) { arrivals.map { it.path } }
    fun arrived(path: String, from: Int = 0) = synchronized(arrivals) { arrivals.drop(from).filter { it.path == path } }
    fun count() = arrivals.size

    private fun ok(data: String) = MockResponse().setHeader("Cache-Control", "no-store")
        .setBody("""{"status":"success","data":$data}""")

    private fun lease(account: String, request: RecordedRequest): MockResponse {
        val now = Instant.now().plusMillis(skewMs)
        val lease = if (legacy) "" else
            ""","lease":{"version":2,"request_nonce":"${request.getHeader("X-Ferrex-Verification-Nonce").orEmpty()}","server_now":"$now"}"""
        return MockResponse().setHeader("Cache-Control", "no-store").setBody("""
            {"status":"success","data":{"account_id":"$account","server_id":"10000000-0000-4000-8000-0000000000f1",
            "policy_revision":1,"corpus_revision":1,"permitted_library_ids":["$LIBRARY"],
            "verified_at":"$now","expires_at":"${now.plusSeconds(leaseSeconds)}"}$lease}
        """.trimIndent())
    }

    private fun libraryList(vararg libraries: LibraryInfo): ByteArray {
        val builder = FlatBufferBuilder(256)
        val offsets = libraries.map { info ->
            val name = builder.createString(info.name)
            Library.startLibrary(builder)
            Library.addName(builder, name)
            Library.addLibraryType(builder, LibraryType.Movies)
            Library.addId(builder, UUID.fromString(info.id).toFlatBufferUuid(builder))
            Library.endLibrary(builder)
        }.toIntArray()
        val root = LibraryList.createLibraryList(builder, LibraryList.createItemsVector(builder, offsets))
        builder.finish(root)
        return builder.sizedByteArray()
    }
}

/** Auth storage in memory; [failCommits] makes every durable write fail. */
internal class MemoryAuthStorage(server: String, signedIn: Boolean, user: String = ACCOUNT) : AuthStorage {
    @Volatile var failCommits = false
    override var serverUrl: String? = server
    override var accessToken: String? = "stored-access".takeIf { signedIn }
    override var refreshToken: String? = "stored-refresh".takeIf { signedIn }
    override var username: String? = "viewer".takeIf { signedIn }
    override var userId: String? = user.takeIf { signedIn }
    override var userDisplayName: String? = null
    override var userAvatarUrl: String? = null
    override var sessionId: String? = null
    override var deviceSessionId: String? = null
    override var localDeviceId: String? = null
    override var requiresPinSetup = false
    override var loginGeneration: String? = "login".takeIf { signedIn }
    override fun commitSession(record: AuthSessionRecord): Boolean {
        if (failCommits) return false
        serverUrl = record.serverUrl; accessToken = record.accessToken; refreshToken = record.refreshToken
        username = record.username; userId = record.userId; userDisplayName = record.userDisplayName
        userAvatarUrl = record.userAvatarUrl; sessionId = record.sessionId; deviceSessionId = record.deviceSessionId
        localDeviceId = record.localDeviceId; requiresPinSetup = record.requiresPinSetup; loginGeneration = record.loginGeneration
        return true
    }
}

/** A collection-save server: one collection; an add commits, its answer is lost, and [addGate] holds it when set. */
internal class SaveServer : CollectionTransport {
    val adds: MutableList<Pair<CollectionAuthority, CollectionAddRequest>> = Collections.synchronizedList(mutableListOf())
    val reads = AtomicInteger()
    private val members: MutableList<CollectionMember> = Collections.synchronizedList(mutableListOf())
    /** The read with this one-based number fails. */
    @Volatile var failRead = 0
    @Volatile var addGate: CompletableDeferred<Unit>? = null
    private val keep = CollectionSummary(CollectionIdentity(KEEP_COLLECTION), "Keep", "manual",
        CollectionOwner("user", ACCOUNT), CollectionVersion(1))
    override suspend fun destinations(authority: CollectionAuthority) = ApiResult.Success(listOf(keep))
    override suspend fun snapshot(authority: CollectionAuthority, collectionId: String): ApiResult<CollectionSnapshot> =
        if (reads.incrementAndGet() == failRead) ApiResult.NetworkError("unanswered")
        else ApiResult.Success(CollectionSnapshot(collectionId, members.toList(), 1L + members.size))
    override suspend fun add(authority: CollectionAuthority, collectionId: String, request: CollectionAddRequest): ApiResult<CollectionAddResponse> {
        adds += authority to request
        addGate?.await()
        val id = request.items.single().mediaId
        members += CollectionMember(id.itemKey, id, "Saved", position = members.size)
        return ApiResult.NetworkError("Response lost")
    }
    override suspend fun remove(authority: CollectionAuthority, collectionId: String, request: CollectionRemoveRequest) =
        ApiResult.NetworkError("offline")
}

/**
 * The app's wiring of the connection host, as AndroidAuthDependencies builds it, over [fake]: the
 * real Rust lifecycle through the binding, AuthManager over [MemoryAuthStorage], the OkHttp stack
 * with its interceptor and 401 hook, collection save bound as the app binds it, and a library
 * repository whose resident data and disk cache the host's access loss clears. Steps run on a test
 * dispatcher whose virtual time is the host's clock (so the one timer is observable); requests run
 * on real IO threads.
 */
internal class ConnectionTestHost(val fake: FakeServer, signedIn: Boolean, cacheRoot: File? = null,
    resolveLink: suspend (String) -> String = { error("Unexpected connection code lookup") }) : AutoCloseable {
    private val scheduler = TestCoroutineScheduler()
    private val main = StandardTestDispatcher(scheduler)
    val scope = CoroutineScope(SupervisorJob() + main)
    private val commands = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val start = Instant.now()
    /** Suspended time so far (the boot clock minus uptime), in µs: a test advancing it is a device sleep. */
    @Volatile var sleptUs = 0L
    @Volatile var networkHints = 0
    val storage = MemoryAuthStorage(fake.url, signedIn)
    private val durability = AuthDurabilityCoordinator(storage)
    val config = ServerConfig()
    val interceptor = AuthInterceptor()
    private val authenticator = TokenRefreshAuthenticator(config, interceptor)
    val http: OkHttpClient = OkHttpClient.Builder().addInterceptor(interceptor).authenticator(authenticator).build()
    val api = FerrexApiClient(http, config)
    private lateinit var lifecycle: ConnectionHost
    val saveServer = SaveServer()
    val saveStore = InMemoryCollectionSaveStore()
    val libraryCache = cacheRoot?.let(::LibraryDiskCache)
    val libraries = libraryCache?.let { LibraryRepository(OkHttpLibrarySyncTransport(http, config), it) }

    /** The authority the app's Save runs under: the lifecycle's session with a current grant. */
    fun collectionAuthority(): CollectionAuthority? = lifecycle.session.value?.let {
        CollectionAuthority.fromVerifiedSession(it.serverUrl, it.user.id, it.sessionKey)
    }
    val save = CollectionSaveController(saveServer, scope, authorityStillCurrent = { collectionAuthority() == it },
        store = saveStore, clock = { Now(1_000_000uL, start.toEpochMilli()) }, requestScope = ::collectionAuthority)
    val target = CollectionSaveTarget(CollectionMediaId("movie", "10000000-0000-4000-8000-0000000000c1"), "Work",
        CollectionCaller(null, "test"))
    val auth = AuthManager(api, storage, config, interceptor, authenticator, "Test", "test",
        durability = durability, commandScope = commands, connected = { lifecycle.session.value },
        signedIn = { server, identity -> lifecycle.signedIn(server, identity) },
        credentialsCleared = { lifecycle.credentialsCleared(it) })
    val connection = ConnectionHost(auth, api, authenticator, interceptor, http.newBuilder().cache(null).build(),
        InMemoryCollectionSaveStore(), scope, config, collections = { save },
        accessLost = { lost ->
            libraries?.clearResidentAuthority()
            if (lost != null) libraryCache?.clearAllForScope(lost)
        },
        // The virtual clock is the host's: its timer and the lifecycle's time agree. A sleep moves the
        // suspend-inclusive clock and nothing else.
        clock = { Now((1_000_000_000L + scheduler.currentTime * 1_000L + sleptUs).toULong(), start.toEpochMilli() + scheduler.currentTime + sleptUs / 1_000L) },
        suspendedUs = { sleptUs }, seed = 7L, refreshNetwork = { networkHints++ },
        resolveLink = resolveLink).also { lifecycle = it }

    init {
        fake.hostClock = { scheduler.currentTime }
        // Save's request scope follows the session and grant, as the app's collector binds it.
        scope.launch {
            combine(connection.session, ContentAccessAuthority.state) { _, _ -> collectionAuthority() }
                .distinctUntilChanged().collect { save.scope(it) }
        }
    }

    val state: ConnectionState? get() = connection.view.value?.state
    val ready: Boolean get() = state is ConnectionState.Ready
    /** The lifecycle's clock now, in µs. */
    val nowUs: Long get() = 1_000_000_000L + scheduler.currentTime * 1_000L + sleptUs
    val retryAtUs: Long? get() = (state as? ConnectionState.Unavailable)?.nextRetryAtUs?.toLong()

    /** Run the host's thread until [done], while its requests answer on real threads. */
    fun settle(what: String = "", done: () -> Boolean) {
        val deadline = System.nanoTime() + 10_000_000_000L
        while (true) {
            scheduler.runCurrent()
            if (done()) return
            check(System.nanoTime() < deadline) { "Not settled ($what): $state" }
            Thread.sleep(5)
        }
    }

    /** Start, and settle on Ready. */
    fun startReady(): ConnectionTestHost = apply { connection.start(); settle("Ready") { ready } }

    /** Await [block] while running the host's thread, which it posts to. */
    fun <T> run(block: suspend () -> T): T {
        val result = commands.async { block() }
        settle("command") { result.isCompleted }
        return runBlocking { result.await() }
    }

    /** Nothing is queued on the host's thread right now. */
    fun idle(): Boolean { Thread.sleep(50); scheduler.runCurrent(); return true }

    /** Run the host's thread for [ms] of real time without moving its clock. */
    fun pump(ms: Long) { val end = System.nanoTime() + ms * 1_000_000L; while (System.nanoTime() < end) { scheduler.runCurrent(); Thread.sleep(2) } }

    /** Let [ms] of host time pass in small steps, so the requests it starts can answer. */
    fun advance(ms: Long) {
        var left = ms
        while (left > 0) {
            val step = minOf(left, 50L)
            scheduler.advanceTimeBy(step); scheduler.runCurrent()
            Thread.sleep(10); scheduler.runCurrent()
            left -= step
        }
    }

    /** Advance host time until [done], at most [maxMs]. */
    fun advanceUntil(what: String, maxMs: Long = 60_000, done: () -> Boolean) {
        var spent = 0L
        while (!done()) {
            check(spent < maxMs) { "Not reached ($what): $state" }
            advance(50); spent += 50
        }
    }

    /** A request outside the lifecycle on the app's client: its status, or -1 when it got no answer. */
    fun outside(path: String = "/api/v1/users/me"): Int = try {
        http.newCall(Request.Builder().url(fake.url.trimEnd('/') + path).build()).execute().use { it.code }
    } catch (_: java.io.IOException) { -1 }

    override fun close() { scope.cancel(); commands.cancel(); durability.close() }
}
