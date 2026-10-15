package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*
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
) : AutoCloseable {
    private val run = WireUuid(UUID.randomUUID().toString())
    @Volatile private var binding: CompanionHttpBinding? = null
    private val transport = http.newBuilder().apply {
        interceptors().clear(); networkInterceptors().clear()
        authenticator(Authenticator.NONE); proxyAuthenticator(Authenticator.NONE); cookieJar(CookieJar.NO_COOKIES)
        followRedirects(false); followSslRedirects(false); retryOnConnectionFailure(false)
    }.build()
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

    fun bind(next: CompanionHttpBinding?) {
        if (binding === next) return
        job?.cancel(); socket?.cancel(); reset(); binding = next
        if (next == null) return
        job = scope.launch {
            var backoff = 1000L
            while (isActive && binding === next && next.current()) {
                val inbox = Channel<String>(128)
                val open = java.util.concurrent.atomic.AtomicBoolean(true)
                pingStarted = now()
                val ws = transport.newWebSocket(next.request("/api/v1/companion/live").build(), object : WebSocketListener() {
                    override fun onOpen(webSocket: WebSocket, response: Response) {
                        if (binding !== next || !next.current()) { webSocket.cancel(); return }
                        webSocket.send(liveJson.encodeToString<LiveClientMessage>(LiveClientMessage.Hello(platform = platform, runId = run)))
                    }
                    override fun onMessage(webSocket: WebSocket, text: String) {
                        if (text.toByteArray().size > 65536 || inbox.trySend(text).isFailure) { inbox.close(); webSocket.cancel() }
                    }
                    override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) { open.set(false); inbox.close() }
                    override fun onClosed(webSocket: WebSocket, code: Int, reason: String) { open.set(false); inbox.close() }
                    override fun onClosing(webSocket: WebSocket, code: Int, reason: String) { open.set(false); webSocket.close(code, reason); inbox.close() }
                })
                socket = ws; lastInput = now()
                val pulse = launch {
                    while (isActive && next.current()) {
                        delay(10_000)
                        if (now() - lastInput >= 30_000) { ws.cancel(); inbox.close(); break }
                        pingStarted = now()
                        if (!send(LiveClientMessage.Ping)) { inbox.close(); break }
                    }
                    if (!next.current()) { ws.cancel(); inbox.close() }
                }
                try {
                    for (text in inbox) {
                        if (!open.get() || binding !== next || !next.current()) break
                        val message = runCatching { liveJson.decodeFromString<LiveServerMessage>(text) }.getOrNull() ?: break
                        lastInput = now()
                        when (message) {
                            is LiveServerMessage.Welcome -> {
                                if (message.version != 1 || message.target.key.accountId.value != next.authority.accountId ||
                                    message.target.key.clientDeviceId.value != next.authority.controllerClientDeviceId) break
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
                                    message.stateSequence))
                            }
                            LiveServerMessage.Replaced -> return@launch
                            else -> event(message)
                        }
                    }
                } finally { pulse.cancel(); inbox.cancel(); ws.cancel(); if (socket === ws) { socket = null; reset() } }
                delay(backoff + (run.value.hashCode().toLong().and(255)))
                backoff = (backoff * 2).coerceAtMost(30_000)
            }
        }
    }
    private fun reset() {
        connection = null; own = null; clock = null; published = null
        pending.forEach { (id, request) -> request.future.complete(CompanionReceipt(id, CompanionOperationStatus.Unknown)) }
        pending.clear(); disconnected()
    }
    fun subscribe(key: LiveTargetKey?) = send(LiveClientMessage.Subscribe(key))
    fun publish(state: LivePlaybackState) { published = state; if (connection != null) send(LiveClientMessage.Publish(state)) }
    fun result(id: WireUuid, outcome: LiveOutcome, stateSequence: Long?) = send(LiveClientMessage.Result(id, outcome, stateSequence))
    fun request(target: LiveTarget, command: CompanionCommand, generation: Long): CompletableFuture<CompanionReceipt> {
        val id = WireUuid(UUID.randomUUID().toString()); val result = CompletableFuture<CompanionReceipt>()
        val action = command.live(generation)
        if (connection == null || action == null || pending.size >= 64 || binding?.current() != true) {
            result.complete(CompanionReceipt(id.value, CompanionOperationStatus.Rejected)); return result
        }
        pending[id.value] = Pending(result, now(), action::class.java.simpleName)
        if (com.ferrex.android.BuildConfig.DEBUG) android.util.Log.d("FerrexLiveControl", "event=sent id=${id.value} kind=${action::class.java.simpleName}")
        if (!send(LiveClientMessage.Control(id, ++sequence, target.key, target.receiver.incarnation, action))) {
            pending.remove(id.value); result.complete(CompanionReceipt(id.value, CompanionOperationStatus.Rejected))
        } else scope.launch { delay(5000); pending.remove(id.value)?.future?.complete(CompanionReceipt(id.value, CompanionOperationStatus.Unknown)) }
        return result
    }
    private fun send(message: LiveClientMessage): Boolean {
        val ws = socket ?: return false
        if (binding?.current() != true || ws.queueSize() > 65536) { ws.cancel(); return false }
        return ws.send(liveJson.encodeToString(message))
    }
    override fun close() { bind(null) }
}
