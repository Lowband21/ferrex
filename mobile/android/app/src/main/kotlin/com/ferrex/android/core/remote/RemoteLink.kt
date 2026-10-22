package com.ferrex.android.core.remote
import kotlinx.coroutines.channels.Channel
import kotlinx.serialization.encodeToString
import kotlinx.serialization.decodeFromString
import okhttp3.*
import okhttp3.HttpUrl.Companion.toHttpUrl

/** One FIFO socket, credentials captured once at upgrade. Main-loop owner sends every Ping. */
internal class RemoteLink(private val http: OkHttpClient) {
    sealed interface Event {
        data object Open : Event
        data class Frame(val frame: ServerFrame,val receivedUs: Long) : Event
        data object Lost : Event
    }
    data class Envelope(val socket: WebSocket,val event: Event)
    val events=Channel<Envelope>(64)
    fun current(envelope: Envelope)=socket===envelope.socket
    @Volatile private var socket: WebSocket?=null
    @Volatile var connected=false
        private set
    fun connect(origin: String,bearer: String) {
        close()
        val url=origin.toHttpUrl().newBuilder().encodedPath("/api/v1/remote").query(null).fragment(null).build().toString()
        socket=http.newWebSocket(Request.Builder().url(url).header("Authorization","Bearer $bearer").build(),object:WebSocketListener() {
            private fun deliver(webSocket: WebSocket,event: Event) {
                if (socket !== webSocket) return
                if (!events.trySend(Envelope(webSocket,event)).isSuccess) webSocket.cancel()
            }
            override fun onOpen(webSocket: WebSocket,response: Response) { deliver(webSocket,Event.Open) }
            override fun onMessage(webSocket: WebSocket,text: String) {
                if (text.toByteArray().size>64*1024) { webSocket.close(1009,"frame limit"); return }
                val frame=runCatching { RemoteWire.json.decodeFromString<ServerFrame>(text) }.getOrNull()
                if(frame==null) { webSocket.close(1002,"invalid remote data"); return }
                deliver(webSocket,Event.Frame(frame,android.os.SystemClock.elapsedRealtimeNanos()/1000))
            }
            override fun onClosed(webSocket: WebSocket,code: Int,reason: String) { if(socket===webSocket) connected=false; deliver(webSocket,Event.Lost) }
            override fun onFailure(webSocket: WebSocket,t: Throwable,response: Response?) { if(socket===webSocket) connected=false; deliver(webSocket,Event.Lost) }
        })
    }
    fun opened() { connected=true }
    fun send(frame: ClientFrame): Boolean {
        val current=socket ?: return false
        val text=RemoteWire.json.encodeToString(frame)
        if(text.toByteArray().size>64*1024 || current.queueSize()>64*64*1024) { connected=false; current.cancel(); return false }
        return current.send(text).also { if(!it) connected=false }
    }
    fun close() { connected=false; socket?.cancel(); socket=null; while(events.tryReceive().isSuccess) {} }
}
