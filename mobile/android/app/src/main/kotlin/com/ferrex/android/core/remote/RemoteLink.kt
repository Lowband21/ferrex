package com.ferrex.android.core.remote
import kotlinx.coroutines.channels.Channel
import kotlinx.serialization.encodeToString
import kotlinx.serialization.decodeFromString
import okhttp3.*
import okhttp3.HttpUrl.Companion.toHttpUrl

/** One FIFO socket, credentials captured once at upgrade. Main-loop owner sends every Ping. */
internal class RemoteLink(private val http: OkHttpClient,private val nowUs: () -> Long = { android.os.SystemClock.elapsedRealtimeNanos()/1000 }) {
    sealed interface Event {
        data object Open : Event
        data class Frame(val frame: ServerFrame,val receivedUs: Long) : Event
        data object Lost : Event
    }
    data class Envelope(val socket: WebSocket,val event: Event)
    val events=Channel<Envelope>(64)
    fun current(envelope: Envelope)=socket===envelope.socket
    @Volatile private var socket: WebSocket?=null
    @Volatile private var receivedAtUs=0L
    @Volatile var connected=false
        private set
    val terminal=kotlinx.coroutines.flow.MutableStateFlow(false)
    val terminated get()=terminal.value
    private fun terminate(webSocket: WebSocket) {
        if(socket!==webSocket) return
        terminal.value=true; connected=false; webSocket.cancel()
    }
    fun connect(origin: String,bearer: String) {
        close()
        terminal.value=false
        receivedAtUs=nowUs()
        val url=com.ferrex.android.core.api.ServerConfig.transportUrl(origin).toHttpUrl().newBuilder().addPathSegments("api/v1/remote").query(null).fragment(null).build().toString()
        socket=http.newWebSocket(com.ferrex.android.core.api.NoReachabilityEvidence.tag(Request.Builder()).url(url).header("Authorization","Bearer $bearer").build(),object:WebSocketListener() {
            private fun deliver(webSocket: WebSocket,event: Event) {
                if (socket !== webSocket) return
                if (!events.trySend(Envelope(webSocket,event)).isSuccess) terminate(webSocket)
            }
            override fun onOpen(webSocket: WebSocket,response: Response) { deliver(webSocket,Event.Open) }
            override fun onMessage(webSocket: WebSocket,text: String) {
                if (text.toByteArray().size>RemoteWire.MAX_MESSAGE_BYTES) { terminate(webSocket); return }
                val frame=runCatching { RemoteWire.json.decodeFromString<ServerFrame>(text) }.getOrNull()
                if(frame==null) { terminate(webSocket); return }
                if(socket===webSocket) receivedAtUs=nowUs()
                deliver(webSocket,Event.Frame(frame,nowUs()))
            }
            override fun onMessage(webSocket: WebSocket,bytes: okio.ByteString) { terminate(webSocket) }
            override fun onClosing(webSocket: WebSocket,code: Int,reason: String) { terminate(webSocket) }
            override fun onClosed(webSocket: WebSocket,code: Int,reason: String) { terminate(webSocket); deliver(webSocket,Event.Lost) }
            override fun onFailure(webSocket: WebSocket,t: Throwable,response: Response?) { terminate(webSocket); deliver(webSocket,Event.Lost) }
        })
    }
    fun opened() { if(!terminated) connected=true }
    /** A queued send is not liveness. Includes upgrade/Welcome and half-open
     * sockets after suspend; the owner's monotonic loop checks on resume too. */
    fun checkLiveness() {
        val current=socket ?: return
        if(nowUs()-receivedAtUs>=30_000_000L) terminate(current)
    }
    fun send(frame: ClientFrame): Boolean {
        val current=socket ?: return false
        val text=RemoteWire.json.encodeToString(frame)
        if(text.toByteArray().size>RemoteWire.MAX_MESSAGE_BYTES || current.queueSize()>2L*RemoteWire.MAX_MESSAGE_BYTES) { terminate(current); return false }
        return current.send(text).also { if(!it) terminate(current) }
    }
    fun close() { connected=false; val old=socket; socket=null; terminal.value=false; old?.cancel(); while(events.tryReceive().isSuccess) {} }
}
