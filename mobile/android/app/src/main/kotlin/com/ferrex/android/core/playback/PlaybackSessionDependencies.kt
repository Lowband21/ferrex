package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ferrexTransport

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.mapSuccess
import com.ferrex.android.core.playback.cut.ExcerptSource
import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.api.AuthRequestBinding
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.contentaccess.ContentAccessState
import com.ferrex.android.core.watch.OkHttpWatchStateTransport
import com.ferrex.android.core.watch.WatchMediaProgress
import com.ferrex.android.navigation.RouteRestoreBinding
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.flow.StateFlow
import okhttp3.OkHttpClient
import okhttp3.HttpUrl.Companion.toHttpUrl
import java.io.IOException
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

/** Process-owned dispatch/flush lifetime; no Activity, view callback, or mutable shared HTTP auth. */
internal class PlaybackSessionDependencies(
    val sessions: StateFlow<SignedInSession?>,
    val authorities: StateFlow<ContentAccessState>,
    private val auth: AuthInterceptor,
    private val processScope: CoroutineScope,
    /** Hears each answer to a credential this session sent; a refusal reaches the connection lifecycle (D6). */
    private val answered: (AuthRequestBinding, Int) -> Unit = auth::answered,
    private val onProgress: (PlaybackRouteContract) -> Unit,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val now: () -> Long = System::currentTimeMillis,
    private val targets: PlaybackTargetAdmission,
    /** Between attempts at a write that the server does not answer. A restart takes about a minute, rarely two. */
    writePauses: List<Long> = listOf(1_000L, 2_000L, 4_000L) + List(23) { 5_000L },
) {
    @Volatile private var closed = false
    /** Capture the existing launch at EOF; its sole progress writer awaits the same terminal write. */
    internal var captureQueueEof: ((BoundPlaybackSession, () -> Boolean) -> PlaybackQueueEofCapture?)? = null
    fun close() { closed = true }
    private val progressQueue = OrderedPlaybackProgress(processScope, writePauses)

    private val client = OkHttpClient.Builder().ferrexTransport()
        .connectTimeout(10, TimeUnit.SECONDS)
        .readTimeout(20, TimeUnit.SECONDS)
        .writeTimeout(20, TimeUnit.SECONDS)
        .callTimeout(5, TimeUnit.SECONDS)
        .retryOnConnectionFailure(false)
        .followRedirects(false)
        .followSslRedirects(false)
        .authenticator(okhttp3.Authenticator.NONE)
        .build()

    fun bind(route: PlaybackRouteContract): BoundPlaybackSession? {
        val target = targets.find(route) ?: return null
        return (bindTarget(target, route) as? PlaybackAdmission.Ready)?.value?.session
    }

    suspend fun admitVideo(id: String): PlaybackAdmission<BoundPlaybackTarget> {
        if (closed) return PlaybackAdmission.Refused(PlaybackAdmissionFailure.AuthorityChanged)
        return when (val target = targets.resolveVideo(id)) {
            is PlaybackAdmission.Ready -> bindTarget(target.value)
            is PlaybackAdmission.Refused -> target
        }
    }

    /** Consume the resolved proof, without consulting the browse archive or trusting a route's owner. */
    fun bindTarget(target: ResolvedPlaybackTarget, route: PlaybackRouteContract = target.route): PlaybackAdmission<BoundPlaybackTarget> {
        val binding = target.authority.route
        fun current() = !closed && target.isCurrent() && RouteRestoreBinding.current(sessions.value, authorities.value) == binding
        if (!current()) return PlaybackAdmission.Refused(PlaybackAdmissionFailure.AuthorityChanged)
        if (!target.matches(route)) return PlaybackAdmission.Refused(PlaybackAdmissionFailure.TargetChanged)
        var installed = false
        fun sessionCurrent(): Boolean {
            if (!installed) return current() // Every new load still consumes its exact fresh proof.
            val next = RouteRestoreBinding.current(sessions.value, authorities.value) ?: return false
            return !closed && next.identity == binding.identity && target.identity.libraryId in next.permittedLibraries
        }
        return PlaybackAdmission.Ready(BoundPlaybackTarget(route, bindSession(route, binding, ::sessionCurrent) { installed = true }))
    }

    /** Both ordinary player variants have already resolved the exact file.
     * Pin this additional connection to the same login and content grant. */
    fun story(route: PlaybackRouteContract): StoryConnection? {
        val session = sessions.value?.takeIf { it.online } ?: return null
        val authority = authorities.value
        val binding = RouteRestoreBinding.current(session, authority) ?: return null
        val library = ordinaryPlaybackTarget(route)?.libraryId ?: return null
        if (closed || library !in binding.permittedLibraries || !validStoryId(route.targetMediaId)) return null
        val url = runCatching { ServerConfig.transportUrl(binding.identity.serverUrl) }.getOrNull() ?: return null
        // Media3 checks every buffer copy. Avoid rebuilding a grant and
        // parsing the URL again while both immutable snapshots are unchanged.
        fun current(): Boolean {
            val login = sessions.value?.takeIf { it.online } ?: return false
            val grant = authorities.value
            return !closed && (login === session && grant === authority ||
                RouteRestoreBinding.current(login, grant) == binding)
        }
        return StoryConnection(url.trimEnd('/'), route.targetMediaId, ::current) { pinnedClient(url, ::current) }
    }

    /** Whether whoever is signed in now still is later on, also while their server cannot be reached. */
    fun login(): () -> Boolean {
        val session = sessions.value
        return {
            !closed && session != null && sessions.value?.let { it.serverUrl == session.serverUrl && it.user.id == session.user.id &&
                it.loginGeneration == session.loginGeneration } == true
        }
    }

    /** The file that was just watched here, for the same login and content grant, and for a moment only.
     * No reporter goes with it: neither progress, a viewing nor a queue ever hears of it. */
    fun excerpt(route: PlaybackRouteContract): ExcerptSource? {
        val session = sessions.value?.takeIf { it.online } ?: return null
        val authority = authorities.value
        val binding = RouteRestoreBinding.current(session, authority) ?: return null
        val library = ordinaryPlaybackTarget(route)?.libraryId ?: return null
        if (closed || library !in binding.permittedLibraries) return null
        val config = runCatching { ServerConfig().apply { setUrl(ServerConfig.transportUrl(binding.identity.serverUrl)) } }.getOrNull() ?: return null
        fun current(): Boolean {
            val login = sessions.value?.takeIf { it.online } ?: return false
            val grant = authorities.value
            return !closed && (login === session && grant === authority || RouteRestoreBinding.current(login, grant) == binding)
        }
        fun client() = pinnedClient(config.requireUrl(), ::current)?.newBuilder()?.retryOnConnectionFailure(true)
        return ExcerptSource(
            current = ::current,
            calls = { request -> client()?.callTimeout(10, TimeUnit.SECONDS)?.build()?.newCall(request.toHttp(config.requireUrl().toHttpUrl())) },
            open = { positionMs ->
                val asked = client()?.build()
                if (asked == null) ApiResult.HttpError(403, "Playback session is no longer authorized")
                else OkHttpPlaybackTicketTransport(asked, config, ioDispatcher = ioDispatcher).fetchTicket(route.targetMediaId).mapSuccess { ticket ->
                    PreparedPlayback(route, PlaybackStreamUrlFactory(config).streamUrl(route.targetMediaId, ticket), positionMs,
                        ticket.expiresInSeconds, playbackDefaults = ticket.playbackDefaults)
                }
            })
    }

    private fun pinnedClient(server: String, current: () -> Boolean, dispatched: AtomicBoolean? = null): OkHttpClient? {
        // Capture credentials before any dispatcher hop, then check again at actual network dispatch.
        val credential = synchronized(auth) {
            if (!current()) null
            else runCatching { auth.bindAuthRequest(sessions.value!!.serverUrl) }.getOrNull()
        } ?: return null
        val bearer = credential.bearer ?: return null
        val origin = server.toHttpUrl()
        return client.newBuilder()
            .addNetworkInterceptor { chain ->
                val request = chain.request()
                val url = request.url
                if (!current() || !auth.isCurrent(credential) || url.scheme != origin.scheme ||
                    url.host != origin.host || url.port != origin.port ||
                    !url.encodedPath.startsWith(origin.encodedPath.trimEnd('/') + "/")) {
                    throw IOException("Playback dispatch authority expired")
                }
                dispatched?.set(true)
                chain.proceed(request.newBuilder().header("Authorization", "Bearer $bearer").build())
                    .also { answered(credential, it.code) }
            }.build()
    }

    private fun bindSession(route: PlaybackRouteContract, binding: RouteRestoreBinding, current: () -> Boolean, onInstalled: () -> Unit): BoundPlaybackSession {
        val captureEof = captureQueueEof

        val config = ServerConfig().apply { setUrl(ServerConfig.transportUrl(binding.identity.serverUrl)) }
        // This config never changes, including after a ticket completes.
        val urlFactory = PlaybackStreamUrlFactory(config)
        fun dispatchClient(dispatched: AtomicBoolean? = null) = pinnedClient(config.requireUrl(), current, dispatched)
        /** For what can be asked twice. A connection kept from the last film may have died since. */
        fun askingClient() = dispatchClient()?.newBuilder()?.retryOnConnectionFailure(true)
        val rejected = ApiResult.HttpError(403, "Playback session is no longer authorized")
        val ticket = object : PlaybackTicketTransport {
            override suspend fun fetchTicket(mediaId: String): ApiResult<PlaybackTicket> {
                val client = askingClient()?.build() ?: return rejected
                val result = OkHttpPlaybackTicketTransport(client, config, ioDispatcher = ioDispatcher).fetchTicket(mediaId)
                return if (current()) result else rejected
            }
        }
        val resume = object : PlaybackResumeProgressProvider {
            override suspend fun fetchResumeProgress(logicalMediaId: String): ApiResult<WatchMediaProgress?> {
                val client = askingClient()?.build() ?: return rejected
                val result = WatchStatePlaybackResumeProgressProvider(
                    OkHttpWatchStateTransport(client, config, ioDispatcher = ioDispatcher),
                ).fetchResumeProgress(logicalMediaId)
                return if (current()) result else rejected
            }
        }
        // Same-account replacement launches share ordering. A new login cannot bypass an uncertain write.
        val progressKey = PlaybackProgressKey(
            binding.identity.serverUrl,
            binding.identity.serverId,
            binding.identity.accountId,
            route.mediaType.name,
            route.logicalMediaId,
        )
        val writerId = Any()
        val writerLock = Any()
        var segment = 0L
        var terminalQueued = false

        fun submitProgress(position: Double, duration: Double, terminal: Boolean): Deferred<ApiResult<Unit>> =
            synchronized(writerLock) {
                if (!current()) return@synchronized CompletableDeferred(rejected)
                if (terminalQueued) {
                    return@synchronized CompletableDeferred(ApiResult.HttpError(409, "Progress segment is terminal"))
                }
                if (terminal) terminalQueued = true
                val dispatched = AtomicBoolean(false)
                // Capture before queuing as well as before the adapter's IO dispatcher hop.
                var capturedClient: OkHttpClient? = dispatchClient(dispatched)
                    ?: return@synchronized CompletableDeferred(rejected)
                progressQueue.submit(
                    key = progressKey,
                    binding = RouteRestoreBinding.current(sessions.value, authorities.value) ?: binding,
                    writer = writerId,
                    segment = segment,
                    terminal = terminal,
                    execute = {
                        // The login may have been renewed before another attempt. It is still the same one.
                        val client = capturedClient ?: dispatchClient(dispatched)
                        capturedClient = null
                        val result = if (client == null) rejected else OkHttpPlaybackProgressReporter(
                            client,
                            config,
                            ioDispatcher = ioDispatcher,
                        ).reportProgress(route, position, duration)
                        // Keep the actual HTTP acknowledgement for ordering, even if authority changed.
                        ProgressAttempt(result, dispatched.get())
                    },
                    acknowledged = {
                        if (terminal && current()) onProgress(route)
                    },
                )
            }

        val progress = object : PlaybackProgressReporter {
            override suspend fun reportProgress(
                route: PlaybackRouteContract,
                positionSeconds: Double,
                durationSeconds: Double,
            ): ApiResult<Unit> {
                val result = submitProgress(positionSeconds, durationSeconds, terminal = false).await()
                return if (current()) result else rejected
            }
        }
        var resumeNativeEnd: (() -> Boolean)? = null
        lateinit var session: BoundPlaybackSession
        session = BoundPlaybackSession(
            // The server may have to read a file it has not seen before it can answer.
            filmCalls = { request -> askingClient()?.callTimeout(10, TimeUnit.SECONDS)?.build()
                ?.newCall(request.toHttp(config.requireUrl().toHttpUrl())) },
            ticket = ticket,
            streamUrl = urlFactory,
            resume = resume,
            progress = progress,
            isCurrent = current,
            onInvalidated = {},
            onProgress = { if (current()) onProgress(route) },
            sessionKey = binding.sessionKey,
            onInstalled = onInstalled,
            flush = { position, duration ->
                if (duration > 0) {
                    submitProgress(position / 1000.0, duration / 1000.0, terminal = true)
                }
            },
            rearmProgress = {
                synchronized(writerLock) {
                    if (terminalQueued && current()) {
                        segment += 1
                        terminalQueued = false
                    }
                }
            },
            resumeEnded = { resumeNativeEnd?.invoke() == true },
            ended = { position, duration ->
                val eofSegment = synchronized(writerLock) { segment }
                val segmentCurrent = { synchronized(writerLock) { segment == eofSegment && current() } }
                // Submit the actual EOF once. A follower may capture continuation
                // only after promotion; it must await this same original receipt.
                val written = if (duration > 0) submitProgress(position / 1000.0, duration / 1000.0, terminal = true) else null
                var consumed = false
                resumeNativeEnd = resume@ {
                    if (consumed || !segmentCurrent()) return@resume false
                    val continuation = captureEof?.invoke(session, segmentCurrent) ?: return@resume false
                    consumed = true
                    processScope.launch {
                        val result = written?.let { receipt ->
                            withTimeoutOrNull(EOF_ANSWER_MS) { receipt.await() }
                                ?: if (segmentCurrent() && continuation.waits()) receipt.await() else null
                        }
                        if (segmentCurrent()) {
                            if (written == null || result is ApiResult.Success) continuation.advance() else continuation.failed()
                        }
                    }
                    true
                }
                resumeNativeEnd?.invoke()
            },
        )
        return session
    }
}

internal class BoundPlaybackSession(
    val ticket: PlaybackTicketTransport?,
    val streamUrl: PlaybackStreamUrlFactory?,
    val resume: PlaybackResumeProgressProvider?,
    val progress: PlaybackProgressReporter?,
    val isCurrent: () -> Boolean,
    val onInvalidated: () -> Unit,
    val onProgress: () -> Unit,
    val flush: (Long, Long) -> Unit,
    val sessionKey: String = "",
    val rearmProgress: () -> Unit = {},
    // Authoritative contexts must supply this and their own identified reporters. No legacy ticket fallback.
    val preparationSource: PlaybackPreparationSource? = null,
    val ended: (Long, Long) -> Unit = flush,
    val replay: ((stillCurrent: () -> Boolean, complete: (String?) -> Unit) -> Boolean)? = null,
    val onInstalled: () -> Unit = {},
    // The producer's captured native source may authorize a fresh replacement even
    // after its original viewing is closed. It cannot revive that viewing's controls.
    val queueStartCurrent: () -> Boolean = isCurrent,
    // Reuses a retained real EOF and its original progress receipt after authority returns.
    val resumeEnded: () -> Boolean = { false },
    // For a session with its own ticket. A preparation source sends the film's requests itself.
    val filmCalls: FilmCalls = { null },
)


private data class PlaybackProgressKey(
    val origin: String,
    val serverId: String,
    val accountId: String,
    val mediaType: String,
    val mediaId: String,
)

/** An answer that takes longer than this does not come from a server that is there. */
private const val EOF_ANSWER_MS = 3_000L

private data class ProgressAttempt(val result: ApiResult<Unit>, val mayHaveReachedServer: Boolean) {
    /** Nobody answered: the server is away, and nothing says what became of the write. */
    val absent get() = result is ApiResult.NetworkError
}

/**
 * One process-owned writer per account/media. Cancelling a view's await never cancels a dispatched POST.
 * A write without an answer is sent again as it was, and everything after it waits: a place written twice is
 * still that place. One that stays without an answer fences this key for the process lifetime: without a server
 * sequence, sending another position cannot be proven safe. No timeout or new login is treated as a rollback.
 */
private class OrderedPlaybackProgress(private val scope: CoroutineScope, private val pauses: List<Long>) {
    private class Work(
        val binding: RouteRestoreBinding,
        val writer: Any,
        val segment: Long,
        val terminal: Boolean,
        val execute: suspend () -> ProgressAttempt,
        val acknowledged: () -> Unit,
        val result: CompletableDeferred<ApiResult<Unit>> = CompletableDeferred(),
    )

    private class Lane {
        val pending = ArrayDeque<Work>()
        var running = false
        var suppression: ApiResult.NetworkError? = null
        var rejectedBinding: RouteRestoreBinding? = null
    }

    private val lock = Any()
    private val lanes = linkedMapOf<PlaybackProgressKey, Lane>()
    private val superseded = ApiResult.HttpError(409, "Progress superseded before dispatch")
    private val uncertain = ApiResult.NetworkError("Progress acknowledgement is uncertain; later writes suppressed")
    private val authNotSubmitted = ApiResult.NetworkError("Progress binding was rejected; write not submitted")
    private val full = ApiResult.NetworkError("Progress queue capacity reached; write not submitted")

    fun submit(
        key: PlaybackProgressKey,
        binding: RouteRestoreBinding,
        writer: Any,
        segment: Long,
        terminal: Boolean,
        execute: suspend () -> ProgressAttempt,
        acknowledged: () -> Unit,
    ): Deferred<ApiResult<Unit>> {
        var worker: Job? = null
        val result = synchronized(lock) {
            if (key !in lanes && lanes.size >= 64) {
                val idle = lanes.entries.firstOrNull { !it.value.running && it.value.suppression == null }
                if (idle != null) lanes.remove(idle.key)
                else return@synchronized CompletableDeferred(full)
            }
            val lane = lanes.getOrPut(key) { Lane() }
            lane.suppression?.let { return@synchronized CompletableDeferred(it) }
            if (lane.rejectedBinding == binding) return@synchronized CompletableDeferred(authNotSubmitted)

            // Only unsent positions in this reporting segment may be superseded. A terminal barrier
            // and another launch's work are never moved or removed by coalescing.
            val iterator = lane.pending.iterator()
            while (iterator.hasNext()) {
                val old = iterator.next()
                if (old.writer === writer && old.segment == segment && !old.terminal) {
                    iterator.remove()
                    old.result.complete(superseded)
                }
            }
            if (lane.pending.size >= 64) return@synchronized CompletableDeferred(full)
            val work = Work(binding, writer, segment, terminal, execute, acknowledged)
            lane.pending.addLast(work)
            if (!lane.running) {
                lane.running = true
                worker = scope.launch(start = CoroutineStart.LAZY) { drain(lane) }
            }
            work.result
        }
        worker?.start()
        return result
    }

    private suspend fun drain(lane: Lane) {
        while (true) {
            val work = synchronized(lock) {
                if (lane.pending.isEmpty()) {
                    lane.running = false
                    null
                } else {
                    lane.pending.removeFirst()
                }
            } ?: return

            val attempt = try {
                settled(work)
            } catch (cancelled: CancellationException) {
                // Process shutdown is not evidence that a dispatched server write was rolled back.
                fence(lane, work)
                throw cancelled
            } catch (failure: Exception) {
                fence(lane, work)
                return
            }
            if (attempt.result !is ApiResult.Success && attempt.mayHaveReachedServer) {
                val authRejection = (attempt.result as? ApiResult.HttpError)?.takeIf {
                    it.code == 401 || it.code == 403
                }
                if (authRejection != null) {
                    // The protected progress endpoint rejects auth before mutation. Retire only
                    // that binding; a queued replacement still checks its captured authority at IO.
                    synchronized(lock) {
                        lane.rejectedBinding = work.binding
                        val pending = lane.pending.iterator()
                        while (pending.hasNext()) {
                            val old = pending.next()
                            if (old.binding == work.binding) {
                                pending.remove()
                                old.result.complete(authNotSubmitted)
                            }
                        }
                        work.result.complete(authRejection)
                    }
                    continue
                }
                fence(lane, work)
                return
            }
            if (attempt.result is ApiResult.Success) work.acknowledged()
            work.result.complete(attempt.result)
        }
    }

    private suspend fun settled(work: Work): ProgressAttempt {
        var attempt = work.execute()
        var reached = attempt.mayHaveReachedServer
        for (pause in pauses) {
            if (!attempt.absent) break
            delay(pause)
            attempt = work.execute()
            reached = reached || attempt.mayHaveReachedServer
        }
        return attempt.copy(mayHaveReachedServer = reached)
    }

    private fun fence(lane: Lane, work: Work) {
        synchronized(lock) {
            lane.suppression = uncertain
            lane.running = false
            work.result.complete(uncertain)
            lane.pending.forEach { it.result.complete(uncertain) }
            lane.pending.clear()
        }
        PlaybackDiagnosticLog.warn(
            "PlaybackSession",
            uncertain.message + "; no automatic replay",
        )
    }
}
