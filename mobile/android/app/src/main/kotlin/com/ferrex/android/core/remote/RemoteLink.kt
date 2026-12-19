package com.ferrex.android.core.remote
import com.ferrex.remote.core.*
import kotlinx.coroutines.channels.Channel
import okhttp3.*
import okhttp3.HttpUrl.Companion.toHttpUrl
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit

/** One FIFO socket, credentials captured once at upgrade. Main-loop owner sends every Ping.
 *  Rust decodes, fences (Welcome identity, boot, roster revision) and pages every frame on
 *  OkHttp's reader thread, and encodes on one writer thread: no wire crossing runs on main. */
internal class RemoteLink(private val http: WebSocket.Factory,private val nowUs: () -> Long = { android.os.SystemClock.elapsedRealtimeNanos()/1000 }) {
    sealed interface Event {
        data object Open : Event
        /** A decoded update; a changed roster arrives whole with it. */
        data class Update(val update: RemoteUpdate,val roster: RosterSnapshot?,val receivedUs: Long) : Event
        data object Lost : Event
    }
    data class Envelope(val socket: WebSocket,val event: Event)
    val events=Channel<Envelope>(64)
    fun current(envelope: Envelope)=socket===envelope.socket
    @Volatile private var socket: WebSocket?=null
    @Volatile private var core: RemoteClientHandle?=null
    @Volatile private var receivedAtUs=0L
    @Volatile var connected=false
        private set
    val terminal=kotlinx.coroutines.flow.MutableStateFlow(false)
    val terminated get()=terminal.value
    /** One thread, so frames reach OkHttp's queue in submission order; it exits when idle. */
    private val writer=ThreadPoolExecutor(1,1,30,TimeUnit.SECONDS,LinkedBlockingQueue()) { Thread(it,"ferrex-remote-writer").apply { isDaemon=true } }
        .apply { allowCoreThreadTimeOut(true) }
    // The first callback can beat newWebSocket's return, especially on a
    // fast loopback bridge. Both paths register the same socket. A previous
    // connection's callback can never claim or terminate its replacement.
    @Synchronized private fun register(client: RemoteClientHandle, candidate: WebSocket): Boolean {
        if(core !== client) return false
        if(socket == null) socket = candidate
        return socket === candidate
    }
    private fun terminate(webSocket: WebSocket, silenceLimitUs: Long? = null) {
        synchronized(this) {
            if(socket !== webSocket || terminated) return
            if (silenceLimitUs != null && nowUs() - receivedAtUs < silenceLimitUs) return
            connected=false
            terminal.value=true
        }
        webSocket.cancel()
    }
    /** `device` is the authenticated identity Welcome must name; `context` fences this socket. */
    fun connect(origin: String,bearer: String,context: RemoteContext,device: DeviceKey) {
        close()
        terminal.value=false
        receivedAtUs=nowUs()
        val client=RemoteClientHandle(context,device)
        core=client
        val url=com.ferrex.android.core.api.ServerConfig.transportUrl(origin).toHttpUrl().newBuilder().addPathSegments("api/v1/remote").query(null).fragment(null).build().toString()
        val opened=http.newWebSocket(com.ferrex.android.core.api.NoReachabilityEvidence.tag(Request.Builder()).url(url).header("Authorization","Bearer $bearer").build(),object:WebSocketListener() {
            private fun deliver(webSocket: WebSocket,event: Event) {
                if (socket !== webSocket) return
                if (!events.trySend(Envelope(webSocket,event)).isSuccess) terminate(webSocket)
            }
            override fun onOpen(webSocket: WebSocket,response: Response) {
                if(register(client,webSocket)) deliver(webSocket,Event.Open)
            }
            override fun onMessage(webSocket: WebSocket,text: String) {
                if(socket!==webSocket) return
                // Oversized, malformed, pre-Welcome or foreign-identity frames end the socket.
                val (update,roster)=try {
                    val update=client.receive(context,text.encodeToByteArray())
                    update to (update as? RemoteUpdate.RosterChanged)?.let { changed -> roster(client,context,changed) ?: return terminate(webSocket) }
                } catch(_: Exception) { return terminate(webSocket) } catch(_: LinkageError) { return terminate(webSocket) }
                synchronized(this@RemoteLink) {
                    if(socket!==webSocket || terminated) return
                    receivedAtUs=nowUs()
                }
                update ?: return // A stale roster revision: valid, already superseded.
                deliver(webSocket,Event.Update(update,roster,nowUs()))
            }
            override fun onMessage(webSocket: WebSocket,bytes: okio.ByteString) { terminate(webSocket) }
            override fun onClosing(webSocket: WebSocket,code: Int,reason: String) { terminate(webSocket) }
            override fun onClosed(webSocket: WebSocket,code: Int,reason: String) { terminate(webSocket); deliver(webSocket,Event.Lost) }
            override fun onFailure(webSocket: WebSocket,t: Throwable,response: Response?) {
                if(!register(client,webSocket)) return
                terminate(webSocket)
                deliver(webSocket,Event.Lost)
            }
        })
        if(!register(client,opened)) opened.cancel()
    }
    /** The whole revision, page by page; null when it is no longer this socket's current one. */
    private fun roster(client: RemoteClientHandle,context: RemoteContext,changed: RemoteUpdate.RosterChanged): RosterSnapshot? {
        val devices=ArrayList<Device>()
        do {
            val page=client.page(context,changed.bootId,changed.revision,devices.size.toULong()) ?: return null
            devices+=page.devices
        } while(page.hasMore && page.devices.isNotEmpty())
        return RosterSnapshot(changed.bootId,changed.revision,devices).takeIf { devices.size.toULong()==changed.total }
    }
    @Synchronized fun opened() { if(socket != null && !terminated) connected=true }
    /** A queued send is not liveness. Includes upgrade/Welcome and half-open
     * sockets after suspend; the owner's monotonic loop checks on resume too. */
    fun checkLiveness(inParty: Boolean = false) {
        val current = socket ?: return
        // A joined screen pings every second even when the app is in the background.
        val limit = if (inParty) 8_000_000L else SILENCE_US
        if (nowUs() - receivedAtUs >= limit) terminate(current, silenceLimitUs = limit)
    }
    /** Queues the frame for this socket. Rust refusing to encode it (invalid values, over
     *  the byte budget) or a saturated socket queue ends the socket. */
    fun send(frame: ClientFrame): Boolean {
        val current=socket ?: return false
        if(terminated) return false
        writer.execute {
            // A failure here ends this socket; it never reaches the process crash handler.
            try {
                if(socket!==current) return@execute
                val text=encodeRemoteClient(frame).decodeToString()
                if(current.queueSize()>2L*MESSAGE_LIMIT || !current.send(text)) terminate(current)
            } catch(_: Exception) { terminate(current) } catch(_: LinkageError) { terminate(current) }
        }
        return true
    }
    fun close() {
        val (old,client)=synchronized(this) {
            val handles = socket to core
            socket=null
            core=null
            connected=false
            terminal.value=false
            handles
        }
        old?.cancel()
        client?.invalidate()
        while(events.tryReceive().isSuccess) {}
    }
    private companion object {
        const val SILENCE_US = 30_000_000L
        val MESSAGE_LIMIT: Long by lazy { remoteMessageLimit().toLong() }
    }
}
