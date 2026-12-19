package com.ferrex.android.core.remote

import com.ferrex.remote.core.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import kotlinx.serialization.json.*
import okhttp3.*
import okhttp3.mockwebserver.*
import org.junit.Test
import org.junit.Assert.*
import java.util.UUID

class RemoteLinkTest {
    private fun id()=UUID.randomUUID().toString()
    private val me=DeviceKey(id(),id())
    private val boot=id()
    private var connection=0uL
    private fun context()=RemoteContext("server",me.accountId,1u,++connection)
    private fun RemoteLink.connect(server: MockWebServer)=connect(server.url("/").toString(),"synthetic",context(),me)
    private fun key(key: DeviceKey)=buildJsonObject { put("account_id",key.accountId); put("client_device_id",key.clientDeviceId) }
    private val welcome=buildJsonObject { put("Welcome",buildJsonObject { put("you",key(me)); put("boot_id",boot); put("server_us",0) }) }.toString()
    private val pong="""{"Pong":{"c0":0,"s1":0,"s2":0}}"""

    @Test fun synchronousUpgradeAndFailureCannotStrandOrRetireTheNextSocket() {
        class Socket(private val request: Request) : WebSocket {
            override fun request() = request
            override fun queueSize() = 0L
            override fun send(text: String) = true
            override fun send(bytes: okio.ByteString) = false
            override fun close(code: Int, reason: String?) = true
            override fun cancel() = Unit
        }
        val attempts = mutableListOf<Pair<Socket, WebSocketListener>>()
        val factory = object : WebSocket.Factory {
            override fun newWebSocket(request: Request, listener: WebSocketListener): WebSocket {
                val socket = Socket(request)
                attempts += socket to listener
                if (attempts.size == 1) {
                    listener.onFailure(socket, java.io.IOException("refused"), null)
                } else {
                    val response = Response.Builder().request(request).protocol(Protocol.HTTP_1_1)
                        .code(101).message("upgrade").build()
                    listener.onOpen(socket, response)
                    listener.onMessage(socket, welcome)
                }
                return socket
            }
        }
        val link = RemoteLink(factory) { 0L }
        try {
            link.connect("http://localhost", "synthetic", context(), me)
            assertTrue(link.terminated)
            val stale = link.events.tryReceive().getOrThrow()
            assertEquals(RemoteLink.Event.Lost, stale.event)
            link.connect("http://localhost", "synthetic", context(), me)
            assertEquals(RemoteLink.Event.Open, link.events.tryReceive().getOrThrow().event)
            link.opened()
            assertTrue((link.events.tryReceive().getOrThrow().event as RemoteLink.Event.Update).update is RemoteUpdate.Welcome)
            val (old, callback) = attempts.first()
            callback.onFailure(old, java.io.IOException("late"), null)
            assertFalse(link.current(stale))
            assertTrue(link.connected)
            assertFalse(link.terminated)
            assertTrue(link.events.tryReceive().isFailure)
        } finally { link.close() }
    }

    @Test fun failingUpgradesBackOffAndConnectivityRestoresTheFastRetry() {
        val backoff = RemoteReconnect()
        var now = 10_000L
        fun delayUntilRetry(): Long {
            backoff.lost(now)
            val delay = (0L..8_000L).first { backoff.ready(now + it) }
            now += delay
            return delay
        }
        assertEquals(250L, delayUntilRetry())
        repeat(6) { delayUntilRetry() }
        assertTrue(delayUntilRetry() in 4_000L..8_000L)
        backoff.lost(now)
        assertFalse(backoff.ready(now))
        backoff.reset()
        assertTrue(backoff.ready(now))
        assertEquals(250L, delayUntilRetry())
    }

    @Test fun halfOpenSocketExpiresDespiteAcceptedWritesAndReconnects()=runBlocking {
        val server=MockWebServer(); val http=OkHttpClient(); var now=0L
        val link=RemoteLink(http,{now})
        try {
            server.enqueue(MockResponse().withWebSocketUpgrade(object: WebSocketListener() {}))
            link.connect(server)
            val opened=withTimeout(5000) { link.events.receive() }
            assertEquals(RemoteLink.Event.Open,opened.event)
            link.opened()
            // Native TCP/WebSocket stays open and accepts sends, but its peer
            // no longer services the application protocol.
            now=29_000_000L
            assertTrue(link.send(ClientFrame.Ping(now.toULong(),0u)))
            link.checkLiveness(); assertFalse(link.terminated)
            now=30_000_000L
            link.checkLiveness(); assertTrue(link.terminated); assertFalse(link.connected)
            server.enqueue(MockResponse().withWebSocketUpgrade(object: WebSocketListener() {
                override fun onOpen(socket: WebSocket,response: Response) { socket.send(welcome); socket.send(pong) }
            }))
            link.connect(server)
            withTimeout(5000) {
                while(true) {
                    val event=link.events.receive()
                    assertTrue(link.current(event))
                    if((event.event as? RemoteLink.Event.Update)?.update is RemoteUpdate.Pong) break
                }
            }
            link.opened(); assertTrue(link.connected); assertFalse(link.terminated)
            now = 37_000_000L
            link.checkLiveness(inParty = true)
            assertFalse(link.terminated)
            now = 39_000_000L
            link.checkLiveness()
            assertFalse(link.terminated)
            link.checkLiveness(inParty = true)
            assertTrue(link.terminated)
        } finally { link.close(); server.shutdown(); http.dispatcher.executorService.shutdownNow(); http.connectionPool.evictAll() }
    }
    @Test fun saturatedDataQueueStillTerminatesAndNewSocketRecovers()=runBlocking {
        val server=MockWebServer(); val http=OkHttpClient()
        try {
            server.enqueue(MockResponse().withWebSocketUpgrade(object: WebSocketListener() {
                override fun onOpen(socket: WebSocket,response: Response) { socket.send(welcome); repeat(100) { socket.send(pong) } }
            }))
            val link=RemoteLink(http,{0L})
            link.connect(server)
            withTimeout(5000) { link.terminal.first { it } }
            assertFalse(link.connected)
            var frames=0
            while(true) { val event=link.events.tryReceive().getOrNull() ?: break; if(event.event is RemoteLink.Event.Update) frames++ }
            assertTrue("actual decoded data filled the queue",frames>=63)
            server.enqueue(MockResponse().withWebSocketUpgrade(object: WebSocketListener() {}))
            link.connect(server)
            val event=withTimeout(5000) { link.events.receive() }
            assertTrue(link.current(event)); assertEquals(RemoteLink.Event.Open,event.event)
            link.opened(); assertTrue(link.connected); assertFalse(link.terminated)
            link.close()
        } finally { server.shutdown(); http.dispatcher.executorService.shutdownNow(); http.connectionPool.evictAll() }
    }
    @Test fun remoteClosingAndInvalidFramesExposeTerminalWithoutLostDelivery()=runBlocking {
        val server=MockWebServer(); val http=OkHttpClient(); val link=RemoteLink(http,{0L})
        try {
            server.enqueue(MockResponse().withWebSocketUpgrade(object: WebSocketListener() {
                override fun onOpen(socket: WebSocket,response: Response) { socket.close(1000,"normal") }
            }))
            link.connect(server)
            withTimeout(5000) { link.terminal.first { it } };assertFalse(link.connected)
            for(invalid in listOf("{}",pong,welcome.replace(me.clientDeviceId,id()))) {
                // Malformed, before Welcome, or a Welcome naming another device.
                server.enqueue(MockResponse().withWebSocketUpgrade(object: WebSocketListener() {
                    override fun onOpen(socket: WebSocket,response: Response) { socket.send(invalid) }
                }))
                link.connect(server)
                withTimeout(5000) { link.terminal.first { it } };assertFalse(invalid,link.connected)
            }
            server.enqueue(MockResponse().withWebSocketUpgrade(object: WebSocketListener() {
                override fun onOpen(socket: WebSocket,response: Response) { socket.send(okio.ByteString.of(1,2,3)) }
            }))
            link.connect(server)
            withTimeout(5000) { link.terminal.first { it } };assertFalse(link.connected)
        } finally { link.close(); server.shutdown(); http.dispatcher.executorService.shutdownNow(); http.connectionPool.evictAll() }
    }
    @Test fun legalEightyDeviceFullHistoryRosterKeepsProductionLinkUsable()=runBlocking {
        val server=MockWebServer();val http=OkHttpClient();val link=RemoteLink(http,{0L})
        val history=List(64) { Remembered(IntentKey(me,id()),IntentOutcome.Done) }
        val devices=List(80) { Device(DeviceKey(me.accountId,id()),Presence.ONLINE,Caps(true,false),deviceState("fixture",true,false,1_000_000u,null,history),null,"desktop",null) }
        // The server's spelling, with each state written by the Rust encoder.
        fun json(device: Device)=buildJsonObject {
            put("key",key(device.key)); put("presence","Online"); put("caps",buildJsonObject { put("video",true); put("audio",false) })
            put("state",Json.parseToJsonElement(encodeRemoteClient(ClientFrame.State(device.state)).decodeToString()).jsonObject.getValue("State"))
            put("platform",device.platform)
        }
        val text=buildJsonObject { put("Roster",buildJsonObject { put("boot_id",boot); put("rev",1); put("devices",JsonArray(devices.map(::json))) }) }.toString()
        assertTrue(text.toByteArray().size>65536);assertTrue(text.toByteArray().size.toULong()<remoteMessageLimit())
        try {
            server.enqueue(MockResponse().withWebSocketUpgrade(object: WebSocketListener() {
                override fun onOpen(socket: WebSocket,response: Response) { socket.send(welcome); socket.send(text) }
            }))
            link.connect(server)
            val roster=withTimeout(5000) {
                var event=link.events.receive()
                while((event.event as? RemoteLink.Event.Update)?.update !is RemoteUpdate.RosterChanged) event=link.events.receive()
                event.event as RemoteLink.Event.Update
            }
            assertEquals("paged back whole and unchanged",RosterSnapshot(boot,1u,devices),roster.roster)
            assertFalse(link.terminated)
        } finally { link.close();server.shutdown();http.dispatcher.executorService.shutdownNow();http.connectionPool.evictAll() }
    }
}
