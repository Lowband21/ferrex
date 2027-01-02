package com.ferrex.android.core.di

import com.ferrex.android.core.api.ferrexTransport

import android.app.Activity
import android.app.Application
import android.os.Bundle
import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import com.ferrex.android.BuildConfig
import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.api.FerrexApiClient
import com.ferrex.android.core.api.PlaysFromTransport
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.api.TokenRefreshAuthenticator
import com.ferrex.android.core.appearance.LookKeeper
import com.ferrex.android.core.appearance.LookSession
import com.ferrex.android.core.appearance.OkHttpLookTransport
import com.ferrex.android.core.auth.AuthDurabilityCoordinator
import com.ferrex.android.core.auth.AuthManager
import com.ferrex.android.core.connection.ConnectionHost
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.collections.CollectionAuthority
import com.ferrex.android.core.collections.CollectionCredentials
import com.ferrex.android.core.collections.CollectionSaveController
import com.ferrex.android.core.collections.OkHttpCollectionOccurrenceResolver
import com.ferrex.android.core.collections.OkHttpCollectionTransport
import com.ferrex.android.core.auth.EncryptedAuthStorage
import com.ferrex.android.core.diagnostics.AndroidDiagnosticsCore
import com.ferrex.android.core.image.FerrexImagePipeline
import com.ferrex.android.core.image.ImageDiskCache
import com.ferrex.android.core.image.ImageRepository
import com.ferrex.android.core.image.OkHttpImageManifestTransport
import com.ferrex.android.core.image.ScopedImageCacheClearer
import com.ferrex.android.core.browse.OkHttpLibraryIndexTransport
import com.ferrex.android.core.browse.LayoutPreferenceRepository
import com.ferrex.android.core.browse.LayoutPreferenceStore
import com.ferrex.android.core.library.LibraryDiskCache
import com.ferrex.android.core.library.LibraryRepository
import com.ferrex.android.core.library.OkHttpLibrarySyncTransport
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.playback.OkHttpPlaybackProgressReporter
import com.ferrex.android.core.playback.OkHttpPlaybackTicketTransport
import com.ferrex.android.core.playback.PlaybackStreamUrlFactory
import com.ferrex.android.core.playback.WatchStatePlaybackResumeProgressProvider
import com.ferrex.android.core.search.LibraryMediaSearchCache
import com.ferrex.android.core.search.MediaSearchRepository
import com.ferrex.android.core.search.OkHttpMediaSearchTransport
import com.ferrex.android.core.watch.ContinueWatchingRepository
import com.ferrex.android.core.watch.OkHttpContinueWatchingTransport
import com.ferrex.android.core.watch.OkHttpWatchStateTransport
import com.ferrex.android.core.watch.WatchRepository
import com.ferrex.android.core.watch.WatchStateInvalidationBus
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import com.ferrex.android.core.home.*
import com.ferrex.android.navigation.RouteRestoreBinding
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import okhttp3.OkHttpClient
import java.util.concurrent.TimeUnit

internal class AndroidAuthDependencies(
    applicationContext: Context,
    deviceName: String,
    private val look: LookKeeper,
) : AndroidSessionServices {
    private val context = applicationContext.applicationContext
    val serverConfig = ServerConfig()
    val authInterceptor = AuthInterceptor()
    val tokenRefreshAuthenticator = TokenRefreshAuthenticator(serverConfig, authInterceptor)

    private val authScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val collectionScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    private val httpClient = OkHttpClient.Builder().ferrexTransport()
        .connectTimeout(10, TimeUnit.SECONDS)
        .readTimeout(20, TimeUnit.SECONDS)
        .writeTimeout(20, TimeUnit.SECONDS)
        .addInterceptor(authInterceptor)
        .authenticator(tokenRefreshAuthenticator)
        .build()

    val streamingHttpClient: OkHttpClient = OkHttpClient.Builder().ferrexTransport()
        .connectTimeout(15, TimeUnit.SECONDS)
        .readTimeout(25, TimeUnit.SECONDS)
        .pingInterval(15, TimeUnit.SECONDS)
        .writeTimeout(30, TimeUnit.SECONDS)
        .retryOnConnectionFailure(true)
        .build()

    private val storage = EncryptedAuthStorage(context)
    private val apiClient = FerrexApiClient(httpClient, serverConfig)
    val playsFromTransport: PlaysFromTransport = apiClient
    val adminTransport by lazy { apiClient.adminTransport(authInterceptor, deviceSessionId = { expected ->
        authManager.authenticatedDeviceIdentity()?.takeIf {
            it.serverUrl == expected.origin && it.accountId == expected.userId && it.sessionKey == expected.sessionKey
        }?.deviceSessionId
    }) {
        connection.session.value?.let { com.ferrex.android.core.admin.AdminIdentity(it.serverUrl, it.user.id, it.sessionKey) }
    } }
    private val libraryCache = LibraryDiskCache.fromContext(context)
    private val imageCache = ImageDiskCache.fromContext(context)
    private val libraryTransport = OkHttpLibrarySyncTransport(httpClient, serverConfig)
    private val imageTransport = OkHttpImageManifestTransport(httpClient, serverConfig)
    private val searchTransport = OkHttpMediaSearchTransport(httpClient, serverConfig, captureReview = { scope ->
        synchronized(authInterceptor) {
            val session = connection.session.value
            if (session == null || session.user.id != scope.userId ||
                com.ferrex.android.core.library.ServerCacheScope.canonicalizeServerUrl(session.serverUrl) != scope.canonicalServerUrl ||
                !ContentAccessAuthority.isCurrent(scope)) null else runCatching {
                val credential = authInterceptor.bindAuthRequest(scope.canonicalServerUrl)
                credential.bearer?.let { bearer -> com.ferrex.android.core.search.DiscoveryReviewCredentials(bearer) {
                    ContentAccessAuthority.isCurrent(scope) && authInterceptor.isCurrent(credential) &&
                        connection.session.value?.sessionKey == session.sessionKey
                } }
            }.getOrNull()
        }
    })
    private val continueWatchingTransport = OkHttpContinueWatchingTransport(httpClient, serverConfig)
    private val watchStateTransport = OkHttpWatchStateTransport(httpClient, serverConfig)

    val playbackTicketTransport = OkHttpPlaybackTicketTransport(httpClient, serverConfig)
    val playbackStreamUrlFactory = PlaybackStreamUrlFactory(serverConfig)
    val playbackProgressReporter = OkHttpPlaybackProgressReporter(httpClient, serverConfig)
    val playbackResumeProgressProvider = WatchStatePlaybackResumeProgressProvider(watchStateTransport)

    private fun libraryIndexBinding() = com.ferrex.android.core.browse.LibraryIndexBinding.current(
        connection.session.value, ContentAccessAuthority.state.value)
    val libraryIndexTransport = OkHttpLibraryIndexTransport(capture = { binding ->
        synchronized(authInterceptor) {
            if (libraryIndexBinding() != binding) null else runCatching {
                val credential = authInterceptor.bindAuthRequest(binding.origin)
                credential.bearer?.let { bearer -> com.ferrex.android.core.browse.LibraryIndexCredentials(bearer) {
                    libraryIndexBinding() == binding && authInterceptor.isCurrent(credential)
                } }
            }.getOrNull()
        }
    })
    private val collectionViewQueries = com.ferrex.android.core.browse.LibraryIndexController(libraryIndexTransport)
    val collectionViewQueryReader: com.ferrex.android.core.collections.CollectionViewQueryReader get() = collectionViewQueries
    internal val collectionViewQueryOwner = com.ferrex.android.core.collections.CollectionViewQueryOwner(collectionViewQueries)
    val watchStateInvalidationBus = WatchStateInvalidationBus()

    val continueWatchingRepository = ContinueWatchingRepository(
        transport = continueWatchingTransport,
    )

    val watchRepository = WatchRepository(
        transport = watchStateTransport,
        invalidationBus = watchStateInvalidationBus,
    )

    val imageRepository = ImageRepository(
        transport = imageTransport,
        cache = imageCache,
    )

    val imagePipeline = FerrexImagePipeline(
        context = context,
        authenticatedHttpClient = httpClient,
        imageDiskCache = imageCache,
    )

    private val scopedImageCacheClearer = ScopedImageCacheClearer(
        manifestCacheClearer = imageRepository,
        imageLoaderClearer = imagePipeline,
    )

    val libraryRepository = LibraryRepository(
        transport = libraryTransport,
        cache = libraryCache,
        imageCacheClearer = scopedImageCacheClearer,
    )

    val searchRepository = MediaSearchRepository(
        transport = searchTransport,
        cache = LibraryMediaSearchCache(libraryRepository),
    ).also { repository -> repository.discoveryReviewStore = com.ferrex.android.core.search.FileDiscoveryReviewStore {
        context.noBackupFilesDir.toPath()
    } }

    val diagnostics = AndroidDiagnosticsCore(
        context = context,
        storage = storage,
        serverConfig = serverConfig,
        libraryCache = libraryCache,
        imageCache = imageCache,
        libraryRepository = libraryRepository,
    )

    private val authDurability = AuthDurabilityCoordinator(storage)

    val authManager: AuthManager = AuthManager(
        api = apiClient,
        storage = storage,
        durability = authDurability,
        serverConfig = serverConfig,
        authInterceptor = authInterceptor,
        tokenRefreshAuthenticator = tokenRefreshAuthenticator,
        deviceName = com.ferrex.android.core.remote.friendlyDeviceName(context),
        appVersion = BuildConfig.VERSION_NAME,
        onResetConnectionCacheClear = ::clearScopedCaches,
        commandScope = authScope,
        tvProofStore = com.ferrex.android.core.auth.TvAuthorizationProofStore(context),
        connected = { connection.session.value },
        signedIn = { server, identity -> connection.signedIn(server, identity) },
        credentialsCleared = { connection.credentialsCleared(it) },
    )

    private fun clearScopedCaches(serverUrl: String, userId: String?) {
        val scope = ServerCacheScope.from(serverUrl, userId)
        libraryCache.clearAllForScope(scope)
        scopedImageCacheClearer.clearAllImages(scope)
    }

    /** The shared connection lifecycle's host (D6): it mints the authority every controller runs under. */
    val connection: ConnectionHost = ConnectionHost(authManager, apiClient, tokenRefreshAuthenticator, authInterceptor,
        // No 401 hook: a refused verification is the lifecycle's to refresh, once (C2).
        verification = httpClient.newBuilder().cache(null).followRedirects(false).followSslRedirects(false)
            .authenticator(okhttp3.Authenticator.NONE)
            .retryOnConnectionFailure(false).callTimeout(10, TimeUnit.SECONDS).build(),
        slot = com.ferrex.android.core.collections.FileCollectionSaveStore(java.io.File(context.noBackupFilesDir, "connection/lease-floor.bin")),
        scope = collectionScope,
        serverConfig = serverConfig,
        collections = { collectionSaveController },
        accessLost = { scope ->
            libraryRepository.clearResidentAuthority()
            continueWatchingRepository.clearResidentAuthority()
            watchRepository.clearResidentAuthority()
            if (scope != null) {
                libraryCache.clearAllForScope(scope)
                scopedImageCacheClearer.clearAllImages(scope)
            }
        },
        clearCache = ::clearScopedCaches,
    )

    internal val tvAuthorization = com.ferrex.android.navigation.TvAuthorizationCoordinator(
        authManager, connection.session, connection.view, authInterceptor, authScope, deviceName, BuildConfig.VERSION_NAME,
        enrollmentStore = com.ferrex.android.core.auth.enrollment.FileEnrollmentStore(
            java.io.File(context.filesDir, "auth/enrollment-recovery.json")),
    )

    /** Phone: "Set up this TV" from a scanned TV invite; continues into [tvAuthorization]'s review. */
    internal val tvSetup by lazy {
        com.ferrex.android.core.connection.PhoneTvSetupCoordinator(collectionScope,
            server = { ServerConfig.publicProfile(serverConfig.serverUrl) },
            continueSignIn = tvAuthorization::acceptLink)
    }

    internal val playbackTargets by lazy {
        com.ferrex.android.core.playback.PlaybackTargetAdmission(::libraryIndexBinding,
            { libraryRepository.state.value }, collectionOccurrenceResolver)
    }

    val playbackSessions by lazy { com.ferrex.android.core.playback.PlaybackSessionDependencies(
        connection.session, ContentAccessAuthority.state, authInterceptor, collectionScope,
        targets = playbackTargets,
        onProgress = { route ->
            watchStateInvalidationBus.notifyWatchStateChanged("playback progress:${route.logicalMediaId}")
        },
    ) }

    @Volatile private var connectedPlaybackRoot: AndroidConnectedPlaybackRoot? = null
    /** Main-looper singleton shared by the service and all phone/TV attachments. */
    internal fun connectedPlayback(): AndroidConnectedPlaybackRoot {
        check(android.os.Looper.myLooper() == android.os.Looper.getMainLooper())
        check(!closed) { "Android dependencies are closed" }
        return connectedPlaybackRoot ?: AndroidConnectedPlaybackRoot(context, authManager, connection, authInterceptor,
            libraryRepository, playbackSessions, streamingHttpClient, httpClient, collectionTransport, authScope, watchStateInvalidationBus, collectionOccurrenceResolver, playbackTargets, watchRepository, imageRepository, imagePipeline, libraryIndexTransport)
            .also { connectedPlaybackRoot = it; it.visibilityChanged(playbackVisibility.visible) }

    }

    private fun collectionAuthority(): CollectionAuthority? =
        connection.session.value?.let { CollectionAuthority.fromVerifiedSession(it.serverUrl, it.user.id, it.sessionKey) }

    // A membership POST is never transparently replayed or re-authenticated into a different session.
    private val collectionHttpClient = httpClient.newBuilder()
        .authenticator(okhttp3.Authenticator.NONE)
        .retryOnConnectionFailure(false)
        .build()
    val collectionTransport = OkHttpCollectionTransport(collectionHttpClient, credentials = {
        collectionAuthority()?.let { authority ->
            authInterceptor.accessToken?.let { CollectionCredentials(authority, it) }
        }
    })
    val artworkTransport = com.ferrex.android.core.artwork.OkHttpArtworkTransport(collectionHttpClient) {
        collectionAuthority()?.let { authority -> authInterceptor.accessToken?.let { CollectionCredentials(authority, it) } }
    }
    val collectionOccurrenceResolver = OkHttpCollectionOccurrenceResolver(collectionHttpClient, credentials = {
        collectionAuthority()?.let { authority -> authInterceptor.accessToken?.let { CollectionCredentials(authority, it) } }
    })
    val collectionSaveController = CollectionSaveController(
        collectionTransport, collectionScope,
        authorityStillCurrent = { collectionAuthority() == it },
        // Pending saves survive process death and are read back on the next sign-in (S8).
        store = com.ferrex.android.core.collections.FileCollectionSaveStore(
            java.io.File(context.noBackupFilesDir, "collection-save/pending.bin"),
        ),
        clock = { com.ferrex.android.core.playback.elapsedNow() },
        storeContext = Dispatchers.IO,
        requestScope = ::collectionAuthority,
    )

    private fun collectionAuthoringBinding(): com.ferrex.android.core.collections.CollectionAuthoringBinding? {
        val authority = collectionAuthority() ?: return null
        val index = libraryIndexBinding() ?: return null
        return runCatching { com.ferrex.android.core.collections.CollectionAuthoringBinding(authority, index) }.getOrNull()
    }
    private val collectionAuthoringTransport = com.ferrex.android.core.collections.OkHttpCollectionAuthoringTransport(collectionHttpClient) { binding ->
        synchronized(authInterceptor) {
            if (collectionAuthoringBinding() != binding) null else runCatching {
                val credential = authInterceptor.bindAuthRequest(binding.scope.origin)
                credential.bearer?.let { bearer -> com.ferrex.android.core.collections.CollectionAuthoringCredentials(bearer) {
                    collectionAuthoringBinding() == binding && authInterceptor.isCurrent(credential)
                } }
            }.getOrNull()
        }
    }
    internal val collectionAuthoringController = com.ferrex.android.core.collections.CollectionAuthoringController(
        collectionAuthoringTransport,
        com.ferrex.android.core.collections.FileCollectionAuthoringJournal({
            com.ferrex.android.core.collections.collectionAuthoringRoot(context.noBackupFilesDir.toPath())
        }),
        collectionScope,
        onStorageFailure = { android.util.Log.e("FerrexCollections", "Could not read collection recovery storage", it) },
    )

    private fun homeBinding(): HomeBinding? {
        val state = ContentAccessAuthority.state.value
        val route = RouteRestoreBinding.current(connection.session.value, state) ?: return null
        val grant = state.snapshot ?: return null
        return HomeBinding(route, grant.policyRevision, grant.corpusRevision)
    }
    val layoutPreferences = LayoutPreferenceRepository(
        LayoutPreferenceStore({ context.noBackupFilesDir.toPath().resolve("ferrex/layout-preferences/v1") }),
        currentBinding = { homeBinding()?.route },
    )
    private val homeTransport = OkHttpHomeTransport(capture = { binding ->
        synchronized(authInterceptor) {
            if (homeBinding() != binding) null else runCatching {
                val credential = authInterceptor.bindAuthRequest(binding.scope.origin)
                credential.bearer?.let { bearer -> HomeCredentials(bearer, { authInterceptor.answered(credential, it) }, { authInterceptor.unanswered(credential) }) {
                    homeBinding() == binding && authInterceptor.isCurrent(credential)
                } }
            }.getOrNull()
        }
    })
    val homeController = HomeController(
        homeTransport,
        HomePendingStore({ homePendingRoot(context.noBackupFilesDir.toPath()) }),
        authorityCurrent = { homeBinding() == it },
    )

    private fun globalWatchBinding() = homeBinding()?.let {
        com.ferrex.android.core.watch.GlobalWatchBinding(it.route, it.policyRevision, it.corpusRevision)
    }
    private val globalWatchTransport = com.ferrex.android.core.watch.OkHttpGlobalWatchTransport(httpClient) { binding ->
        synchronized(authInterceptor) {
            if (globalWatchBinding() != binding) null else runCatching {
                val credential = authInterceptor.bindAuthRequest(binding.scope.origin)
                credential.bearer?.let { bearer -> com.ferrex.android.core.watch.GlobalWatchCredentials(bearer) {
                    globalWatchBinding() == binding && authInterceptor.isCurrent(credential)
                } }
            }.getOrNull()
        }
    }
    private val globalWatchOwner = com.ferrex.android.core.watch.GlobalWatchOwner(
        globalWatchTransport,
        com.ferrex.android.core.watch.FileManualWatchStore({
            context.noBackupFilesDir.toPath().toRealPath().resolve("ferrex/manual-watch/v1")
        }),
        authScope, ::globalWatchBinding,
        features = { binding ->
            val actual = connectedPlaybackRoot?.channels?.admittedState()
            val channelBinding = actual?.binding
            val capability = actual?.capabilities?.personal_channels?.takeIf { it.version == 1 }
            if (channelBinding?.route == binding.route && channelBinding.policyRevision == binding.policyRevision &&
                channelBinding.corpusRevision == binding.corpusRevision && capability != null)
                com.ferrex.android.core.watch.GlobalWatchFeatures(capability.manual_watch_commands, capability.undo)
            else com.ferrex.android.core.watch.GlobalWatchFeatures()
        },
        committed = watchRepository::globalWatchCommitted,
    ).also { owner ->
        watchRepository.installGlobalWatch(owner)
        watchRepository.bulkWatch.install {
            globalWatchBinding()?.takeIf {globalWatchTransport.current(it)}?.let { binding ->
                com.ferrex.android.core.watch.BulkWatchSession(binding.scope.toString(),{globalWatchBinding()==binding && globalWatchTransport.current(binding)},
                    {request -> globalWatchTransport.previewBulk(binding,request)},
                    {request,body -> globalWatchTransport.bulkCommand(binding,request,body)},
                    {com.ferrex.android.core.watch.bulkWatchSupported(binding,connectedPlaybackRoot?.channels?.admittedState())})
            }
        }
    }

    private fun lookSession(session: SignedInSession?) =
        session?.let { LookSession(it.serverUrl, it.user.id, it.sessionKey, confirmed = it.online) }
    private val lookTransport = OkHttpLookTransport(httpClient, authInterceptor) { lookSession(connection.session.value) }

    private val connectivityManager = context.getSystemService(ConnectivityManager::class.java)
    private val reconnectNetworkCallback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) = connection.networkAvailable()
    }

    // The lifecycle's foreground signal: it verifies access when needed, and alone asks Save to check again (D24).
    private val leaseLifecycle = object : Application.ActivityLifecycleCallbacks {
        override fun onActivityResumed(activity: Activity) = connection.resumed()
        override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) = Unit
        override fun onActivityStarted(activity: Activity) = Unit
        override fun onActivityPaused(activity: Activity) = Unit
        override fun onActivityStopped(activity: Activity) = Unit
        override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) = Unit
        override fun onActivityDestroyed(activity: Activity) = Unit
    }

    private val playbackVisibility = com.ferrex.android.core.playback.PlaybackActivityVisibility { visible ->
        connectedPlaybackRoot?.visibilityChanged(visible)
        look.inFront(visible)
    }

    private var started = false
    private var closed = false
    private var networkCallbackRegistered = false

    @Synchronized
    override fun start() {
        check(!closed) { "Android dependencies are closed" }
        if (started) return
        connectivityManager?.registerDefaultNetworkCallback(reconnectNetworkCallback)
        networkCallbackRegistered = connectivityManager != null
        started = true
        (context as? Application)?.registerActivityLifecycleCallbacks(leaseLifecycle)
        (context as? Application)?.registerActivityLifecycleCallbacks(playbackVisibility)
        authScope.launch(Dispatchers.Main.immediate) {
            if (!closed) connectedPlayback().channels.state.collect { globalWatchOwner.capabilitiesChanged() }
        }
        authScope.launch(Dispatchers.Main.immediate) {
            watchStateInvalidationBus.events.collect { event ->
                if (!event.reason.startsWith("identified watch command:")) globalWatchOwner.invalidateFacts()
            }
        }
        authScope.launch(Dispatchers.Main.immediate) {
            combine(connection.session, ContentAccessAuthority.state) { _, _ -> homeBinding() }
                .distinctUntilChanged().collectLatest { binding ->
                    layoutPreferences.bind(binding?.route)
                    homeController.bind(binding)
                    globalWatchOwner.bind(globalWatchBinding())
                }
        }
        authScope.launch(Dispatchers.Main.immediate) {
            combine(connection.session, ContentAccessAuthority.state) { _, _ ->
                collectionAuthority() to collectionAuthoringBinding()
            }.distinctUntilChanged().collect { (membership, authoring) ->
                collectionSaveController.scope(membership)
                collectionAuthoringController.bind(authoring)
            }
        }
        authScope.launch(Dispatchers.Main.immediate) {
            look.follow(connection.session.map(::lookSession), lookTransport, authInterceptor.credentialRevision)
        }
    }

    override suspend fun initializeAuthentication() {
        connection.start()
    }

    @Synchronized
    override fun close() {
        if (closed) return
        closed = true
        try {
            (context as? Application)?.unregisterActivityLifecycleCallbacks(leaseLifecycle)
            (context as? Application)?.unregisterActivityLifecycleCallbacks(playbackVisibility)
            playbackVisibility.close()
            if (networkCallbackRegistered) {
                networkCallbackRegistered = false
                connectivityManager?.unregisterNetworkCallback(reconnectNetworkCallback)
            }
        } finally {
            connectedPlaybackRoot?.close()
            collectionViewQueryOwner.close()
            collectionViewQueries.close()
            tvAuthorization.close()
            playbackSessions.close()
            com.ferrex.android.core.playback.service.PlaybackServiceConnection.close()
            collectionAuthoringController.close()
            homeController.close()
            globalWatchOwner.close()
            layoutPreferences.close()
            serverConfig.close()
            authDurability.close()
            authScope.cancel()
            collectionScope.cancel()
        }
    }
}
