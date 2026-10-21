package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.diagnostics.DiagnosticLog
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel
import kotlinx.serialization.*
import okhttp3.*
import java.time.Instant
import java.util.UUID
import java.util.concurrent.CompletableFuture

/** Single application connection. It has no dependency on playback or recovery storage. */
internal class LiveCompanionConnection(
    private val scope: CoroutineScope, private val http: OkHttpClient, private val now: () -> Long,
    private val platform: ReceiverPlatform,
    private val selected: (LiveTargetKey) -> LiveTargetKey?,
    private val event: (LiveServerMessage) -> Unit,
    private val disconnected: () -> Unit,
    private val execute: (LiveServerMessage.Execute, Long) -> Unit,
    private val socketFactory: (OkHttpClient, Request, WebSocketListener) -> WebSocket = { client, request, listener -> client.newWebSocket(request, listener) },
    private val preferReliable: Boolean = false,
    private val protocol: (Int) -> Unit = {},
    private val negotiateProtocol: (suspend () -> Int?)? = null,
) : AutoCloseable {
    private val run = WireUuid(UUID.randomUUID().toString())
    @Volatile private var binding: CompanionHttpBinding? = null
    private val transport = http.newBuilder().apply {
        interceptors().clear(); networkInterceptors().clear()
        authenticator(Authenticator.NONE); proxyAuthenticator(Authenticator.NONE); cookieJar(CookieJar.NO_COOKIES)
        followRedirects(false); followSslRedirects(false); retryOnConnectionFailure(false)
    }.build()
    private val attempts = java.util.concurrent.atomic.AtomicLong()
    private var job: Job? = null
    private var socket: WebSocket? = null
    private var connection: WireUuid? = null
    private var own: LiveTarget? = null
    private var sequence = 0L
    private var clock: CompanionServiceClock? = null
    private var pingStarted = 0L
    private var lastInput = 0L
    private data class Pending(val future: CompletableFuture<CompanionReceipt>, val sentAt: Long, val kind: String)
    private val pending = linkedMapOf<String, Pending>()
    private var published: LivePlaybackState? = null
    private var version = 1

    private fun report(message: String) {
        DiagnosticLog.info("CompanionLive", message)
        if (com.ferrex.android.BuildConfig.DEBUG) android.util.Log.d("FerrexCompanionLive", message)
    }
    fun bind(next: CompanionHttpBinding?, reconnect: Boolean = false) {
        if (binding === next && !reconnect) return
        report("Binding available=${next != null}")
        synchronized(attempts) { attempts.incrementAndGet() } // Retire callbacks before cancelling the prior socket.
        job?.cancel(); socket?.cancel(); reset(); binding = next
        if (next == null) return
        job = scope.launch {
            var backoff = 1000L
            while (isActive && binding === next && next.current()) {
                val attempt = synchronized(attempts) { attempts.incrementAndGet() }
                fun currentAttempt() = attempts.get() == attempt && binding === next && next.current()
                val inbox = Channel<String>(128)
                val open = java.util.concurrent.atomic.AtomicBoolean(true)
                val requestedVersion = if (negotiateProtocol != null) {
                    val negotiated = negotiateProtocol.invoke()
                    if (!currentAttempt()) break
                    if (negotiated !in 1..3) {
                        delay(backoff); backoff = (backoff * 2).coerceAtMost(30_000); continue
                    }
                    requireNotNull(negotiated)
                } else if (preferReliable) 2 else 1
                pingStarted = now()
                val ws = socketFactory(transport, next.request("/api/v1/companion/live").build(), object : WebSocketListener() {
                    override fun onOpen(webSocket: WebSocket, response: Response) {
                        synchronized(attempts) {
                            if (!currentAttempt()) { webSocket.cancel(); return }
                            webSocket.send(liveJson.encodeToString<LiveClientMessage>(LiveClientMessage.Hello(version = requestedVersion, platform = platform, runId = run)))
                        }
                    }
                    override fun onMessage(webSocket: WebSocket, text: String) {
                        if (!currentAttempt()) { webSocket.cancel(); return }
                        if (text.toByteArray().size > 65536 || inbox.trySend(text).isFailure) { inbox.close(); webSocket.cancel() }
                    }
                    override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                        if (currentAttempt()) report("Connection failed: status=${response?.code ?: 0} kind=${t.javaClass.simpleName}")
                        open.set(false); inbox.close()
                    }
                    override fun onClosed(webSocket: WebSocket, code: Int, reason: String) { open.set(false); inbox.close() }
                    override fun onClosing(webSocket: WebSocket, code: Int, reason: String) { open.set(false); webSocket.close(code, reason); inbox.close() }
                })
                if (!isActive || !currentAttempt()) { ws.cancel(); inbox.cancel(); break }
                socket = ws; lastInput = now()
                val pulse = launch {
                    while (isActive && currentAttempt()) {
                        delay(10_000)
                        if (now() - lastInput >= 30_000) { ws.cancel(); inbox.close(); break }
                        pingStarted = now()
                        if (!currentAttempt() || !ws.send(liveJson.encodeToString<LiveClientMessage>(LiveClientMessage.Ping))) { inbox.close(); break }
                    }
                    if (!currentAttempt()) { ws.cancel(); inbox.close() }
                }
                try {
                    for (text in inbox) {
                        if (!open.get() || !currentAttempt()) break
                        val message = runCatching { liveJson.decodeFromString<LiveServerMessage>(text) }.getOrNull()
                        if (message == null) { report("Response did not match the live protocol"); break }
                        lastInput = now()
                        when (message) {
                            is LiveServerMessage.Welcome -> {
                                if (message.version !in 1..requestedVersion || requestedVersion == 3 && message.version != 3 || message.target.key.accountId.value != next.authority.accountId ||
                                    message.target.key.clientDeviceId.value != next.authority.controllerClientDeviceId) break
                                version = message.version
                                protocol(version)
                                report("Receiver connection established")
                                connection = message.connectionId; own = message.target; sequence = 0; backoff = 1000
                                clock = CompanionServiceClock.capture(message.serverTime, pingStarted, now())
                                send(LiveClientMessage.Subscribe(selected(message.target.key)))
                                published?.let { send(LiveClientMessage.Publish(it)) }
                                event(message)
                            }
                            is LiveServerMessage.Pong -> clock = CompanionServiceClock.capture(message.serverTime, pingStarted, now())
                            is LiveServerMessage.Execute -> {
                                val deadline = clock?.let { runCatching { it.deadline(message.expiresAt) }.getOrNull() } ?: 0
                                if (message.incarnation != own?.receiver?.incarnation || deadline <= now())
                                    result(message.id, LiveOutcome.Expired, null)
                                else execute(message, minOf(deadline, now() + 5000))
                            }
                            is LiveServerMessage.Result -> pending.remove(message.id.value)?.let { request ->
                                if (com.ferrex.android.BuildConfig.DEBUG) android.util.Log.d("FerrexLiveControl",
                                    "event=result id=${message.id.value} kind=${request.kind} outcome=${message.outcome} elapsed_ms=${now() - request.sentAt}")
                                request.future.complete(CompanionReceipt(message.id.value,
                                    when (message.outcome) { LiveOutcome.Observed -> CompanionOperationStatus.Observed; LiveOutcome.Rejected -> CompanionOperationStatus.Rejected; else -> CompanionOperationStatus.Unknown },
                                    message.stateSequence, failure = when (message.outcome) {
                                        LiveOutcome.Observed -> null
                                        LiveOutcome.Rejected -> companionProblem("playback_changed")
                                        LiveOutcome.Expired -> companionProblem("command_expired", uncertain = true)
                                        LiveOutcome.Disconnected -> companionProblem("connection_lost", uncertain = true)
                                    }))
                            }
                            LiveServerMessage.Replaced -> return@launch
                            else -> event(message)
                        }
                    }
                } finally {
                    synchronized(attempts) { attempts.compareAndSet(attempt, attempt + 1) }
                    pulse.cancel(); inbox.cancel(); ws.cancel()
                    if (socket === ws) { socket = null; reset() }
                }
                delay(backoff + (run.value.hashCode().toLong().and(255)))
                backoff = (backoff * 2).coerceAtMost(30_000)
            }
        }
    }
    /** An explicit device check may reconnect observation, never replay a control. */
    fun refresh(selected: LiveTargetKey?): Boolean {
        val current = binding?.takeIf { it.current() } ?: return false
        if (connection != null) return subscribe(selected)
        bind(current, reconnect = true)
        return true
    }
    private fun reset() {
        connection = null; own = null; clock = null; published = null; protocol(0)
        pending.forEach { (id, request) -> request.future.complete(CompanionReceipt(id, CompanionOperationStatus.Unknown, failure = companionProblem("connection_lost", uncertain = true))) }
        pending.clear(); disconnected()
    }
    fun subscribe(key: LiveTargetKey?) = send(LiveClientMessage.Subscribe(key))
    fun publish(state: LivePlaybackState) { published = state; if (connection != null) send(LiveClientMessage.Publish(state)) }
    fun result(id: WireUuid, outcome: LiveOutcome, stateSequence: Long?) = send(LiveClientMessage.Result(id, outcome, stateSequence))
    fun request(target: LiveTarget, command: CompanionCommand, generation: Long, session: PlaybackSessionFence? = null,
        controlEpoch: Long = 0): CompletableFuture<CompanionReceipt> {
        val id = WireUuid(UUID.randomUUID().toString()); val result = CompletableFuture<CompanionReceipt>()
        val action = command.live(generation)
        if (connection == null || action == null || pending.size >= 64 || binding?.current() != true) {
            result.complete(CompanionReceipt(id.value, CompanionOperationStatus.Rejected, failure = companionProblem("connection_lost"))); return result
        }
        pending[id.value] = Pending(result, now(), action::class.java.simpleName)
        if (com.ferrex.android.BuildConfig.DEBUG) android.util.Log.d("FerrexLiveControl", "event=sent id=${id.value} kind=${action::class.java.simpleName}")
        if (!send(LiveClientMessage.Control(id, ++sequence, target.key, target.receiver.incarnation, action, session.takeIf { version >= 2 }, if (version >= 2) controlEpoch else 0))) {
            pending.remove(id.value); result.complete(CompanionReceipt(id.value, CompanionOperationStatus.Rejected, failure = companionProblem("connection_lost")))
        } else scope.launch { delay(5000); pending.remove(id.value)?.future?.complete(CompanionReceipt(id.value, CompanionOperationStatus.Unknown, failure = companionProblem("command_expired", uncertain = true))) }
        return result
    }
    private fun send(message: LiveClientMessage): Boolean {
        val ws = socket ?: return false
        if (binding?.current() != true || ws.queueSize() > 65536) { ws.cancel(); return false }
        if (message is LiveClientMessage.Publish && version == 3 && message.state.nativeObservationRevision == null) return false
        val compatible = if (message is LiveClientMessage.Publish && version < 3)
            message.copy(state = message.state.copy(nativeObservationRevision = null)) else message
        return ws.send(liveJson.encodeToString(compatible))
    }
    override fun close() { bind(null) }
}
